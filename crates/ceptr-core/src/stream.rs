//! I/O stream abstraction for receptor-to-external communication.
//!
//! Streams bridge the ceptr runtime to external I/O: files, sockets,
//! and in-memory buffers. Each stream supports read/write operations
//! with delimiter-based scanning.
//!
//! ## Stream Types
//!
//! | Type | Backing | Use case |
//! |------|---------|----------|
//! | [`StreamKind::Memory`] | `Vec<u8>` buffer | Testing, internal pipes |
//! | [`StreamKind::File`] | `std::fs::File` | Log files, data persistence |
//! | [`StreamKind::Socket`] | `TcpStream` | Network communication |
//!
//! ## Socket Listener
//!
//! [`SocketListener`] binds to a port and accepts connections in a
//! background thread. Each accepted connection produces a new socket
//! stream via a callback.
//!
//! Maps from C: `stream.c` (`_st_new_unix_stream`, `_st_new_socket_stream`,
//! `_st_new_socket_listener`, `_st_stream_read`, `_st_stream_write`, `_st_kill`).

use std::io::{self, Read, Write};
use std::net::{TcpStream, TcpListener};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use std::thread;

/// The underlying I/O transport for a stream.
pub enum StreamKind {
    /// In-memory buffer (for testing and internal pipes).
    Memory {
        /// Read buffer
        buffer: Vec<u8>,
        /// Current read position
        read_pos: usize,
    },
    /// File-backed stream.
    File(std::fs::File),
    /// TCP socket stream.
    ///
    /// Maps from C: socket streams in `stream.c`.
    Socket(TcpStream),
    /// Standard input stream.
    ///
    /// Wraps `std::io::stdin()` for reading from the process's stdin.
    /// Maps from C: `makeShell` (shell.c) which uses `STDIN_FILENO`.
    Stdin,
    /// Standard output stream.
    ///
    /// Wraps `std::io::stdout()` for writing to the process's stdout.
    /// Maps from C: `makeShell` (shell.c) which uses `STDOUT_FILENO`.
    Stdout,
}

/// Callback info for unblocking a process when stream data arrives.
///
/// When a process blocks on a stream read, this struct records which
/// process to wake up and what symbol to wrap the result in.
///
/// Maps from C: `processUnblocker` (process.c:36) — the stream's
/// `callback_arg1` (queue pointer) and `callback_arg2` (context ID).
#[derive(Debug, Clone)]
pub struct UnblockerInfo {
    /// The process context ID to wake up.
    pub process_id: usize,
    /// The symbol to use for the result node.
    pub result_symbol: ceptr_tree::SemanticID,
}

/// A stream with delimiter-based scanning and alive/dead state.
///
/// Wraps a [`StreamKind`] transport with buffering, delimiter scanning,
/// and lifecycle management. Streams are the bridge between the ceptr
/// runtime and external I/O (files, sockets, memory buffers).
///
/// Maps from C: `Stream` struct (ceptr_types.h).
pub struct Stream {
    /// The underlying I/O transport.
    kind: StreamKind,
    /// Whether the stream is still open for reading/writing.
    alive: bool,
    /// Delimiter byte(s) for scanning (default: `\n`).
    ///
    /// C (stream.h:20) supports multi-byte delimiters via `char *delim`
    /// and `int delim_len` (e.g., `DELIM_CRLF = "\r\n"`).
    delimiter: Vec<u8>,
    /// Write buffer (for memory streams).
    write_buffer: Vec<u8>,
    /// Optional: process to unblock when data arrives.
    ///
    /// Maps from C: `processUnblocker` callback (process.c:36).
    pub unblocker: Option<UnblockerInfo>,
}

impl Stream {
    /// Create a new in-memory stream with the given initial data.
    ///
    /// Useful for testing or piping data between receptors.
    pub fn new_memory(data: &[u8]) -> Self {
        Stream {
            kind: StreamKind::Memory {
                buffer: data.to_vec(),
                read_pos: 0,
            },
            alive: true,
            delimiter: vec![b'\n'],
            write_buffer: Vec::new(),
            unblocker: None,
        }
    }

    /// Create a new file-backed stream.
    ///
    /// Maps from `_st_new_unix_stream` (stream.c).
    pub fn new_file(file: std::fs::File) -> Self {
        Stream {
            kind: StreamKind::File(file),
            alive: true,
            delimiter: vec![b'\n'],
            write_buffer: Vec::new(),
            unblocker: None,
        }
    }

    /// Create a new TCP socket stream.
    ///
    /// Maps from `_st_new_socket_stream` (stream.c).
    pub fn new_socket(stream: TcpStream) -> Self {
        Stream {
            kind: StreamKind::Socket(stream),
            alive: true,
            delimiter: vec![b'\n'],
            write_buffer: Vec::new(),
            unblocker: None,
        }
    }

    /// Create a stream wrapping standard input.
    ///
    /// Maps from C: `makeShell` (shell.c) stdin setup.
    pub fn new_stdin() -> Self {
        Stream {
            kind: StreamKind::Stdin,
            alive: true,
            delimiter: vec![b'\n'],
            write_buffer: Vec::new(),
            unblocker: None,
        }
    }

    /// Create a stream wrapping standard output.
    ///
    /// Maps from C: `makeShell` (shell.c) stdout setup.
    pub fn new_stdout() -> Self {
        Stream {
            kind: StreamKind::Stdout,
            alive: true,
            delimiter: vec![b'\n'],
            write_buffer: Vec::new(),
            unblocker: None,
        }
    }

    /// Set the delimiter byte for scanning.
    pub fn set_delimiter(&mut self, delim: u8) {
        self.delimiter = vec![delim];
    }

    /// Set a multi-byte delimiter for scanning (e.g., `b"\r\n"` for CRLF).
    ///
    /// Maps from C: `st->delim` / `st->delim_len` (stream.h:20).
    pub fn set_delimiter_bytes(&mut self, delim: &[u8]) {
        self.delimiter = delim.to_vec();
    }

    /// Set the process unblocker callback info.
    ///
    /// When data arrives on this stream, the identified process should be
    /// unblocked (woken up) with the data as the result.
    ///
    /// Maps from C: setting `st->callback` to `processUnblocker` (process.c:36).
    pub fn set_unblocker(&mut self, info: UnblockerInfo) {
        self.unblocker = Some(info);
    }

    /// Take the unblocker info (if set), consuming it.
    ///
    /// Returns the `UnblockerInfo` if one was set, clearing it from the stream.
    /// Used to unblock the waiting process after data arrives.
    pub fn take_unblocker(&mut self) -> Option<UnblockerInfo> {
        self.unblocker.take()
    }

    /// Check if the stream is still alive (open).
    ///
    /// Maps from `_st_is_alive` (stream.c).
    pub fn alive(&self) -> bool {
        self.alive
    }

    /// Kill the stream (mark it as dead / closed).
    ///
    /// Maps from `_st_kill` (stream.c).
    pub fn kill(&mut self) {
        self.alive = false;
    }

    /// Close the stream gracefully.
    ///
    /// Maps from `_st_close_stream` (stream.c).
    pub fn close(&mut self) {
        self.alive = false;
    }

    /// Read bytes up to the next delimiter (or EOF).
    ///
    /// Returns the bytes read (not including the delimiter), or `None`
    /// if the stream is dead or at EOF.
    ///
    /// Maps from `_st_stream_read` / `__st_scan` (stream.c).
    pub fn read_line(&mut self) -> Option<Vec<u8>> {
        if !self.alive {
            return None;
        }

        let delim = self.delimiter.clone();
        match &mut self.kind {
            StreamKind::Memory { buffer, read_pos } => {
                if *read_pos > buffer.len() {
                    self.alive = false;
                    return None;
                }
                // At exactly buffer.len() we may still have a trailing
                // empty segment if the previous read consumed a delimiter.
                if *read_pos == buffer.len() {
                    self.alive = false;
                    // Return empty segment only if buffer ends with delimiter
                    if buffer.len() >= delim.len()
                        && buffer[buffer.len() - delim.len()..] == delim[..]
                    {
                        *read_pos = buffer.len() + 1; // prevent re-entry
                        return Some(Vec::new());
                    }
                    return None;
                }
                let start = *read_pos;
                // Scan for multi-byte delimiter match.
                // C (stream.c:143-149): character-by-character matching.
                let end = find_delimiter(&buffer[start..], &delim)
                    .map(|p| start + p)
                    .unwrap_or(buffer.len());
                let result = buffer[start..end].to_vec();
                *read_pos = if end < buffer.len() { end + delim.len() } else { end };
                // If we hit end-of-buffer without a delimiter, mark dead
                if end == buffer.len() {
                    self.alive = false;
                }
                Some(result)
            }
            StreamKind::File(file) => {
                read_byte_stream(file, &delim, &mut self.alive)
            }
            StreamKind::Socket(ref mut sock) => {
                read_byte_stream(sock, &delim, &mut self.alive)
            }
            StreamKind::Stdin => {
                let mut stdin = io::stdin().lock();
                read_byte_stream(&mut stdin, &delim, &mut self.alive)
            }
            StreamKind::Stdout => {
                // Stdout is write-only
                None
            }
        }
    }

    /// Write bytes to the stream.
    ///
    /// Maps from `_st_stream_write` (stream.c).
    pub fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if !self.alive {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "stream is dead"));
        }

        match &mut self.kind {
            StreamKind::Memory { buffer, .. } => {
                buffer.extend_from_slice(data);
                Ok(data.len())
            }
            StreamKind::File(file) => file.write(data),
            StreamKind::Socket(sock) => sock.write(data),
            StreamKind::Stdout => {
                let mut stdout = io::stdout().lock();
                let n = stdout.write(data)?;
                stdout.flush()?;
                Ok(n)
            }
            StreamKind::Stdin => {
                Err(io::Error::new(io::ErrorKind::Unsupported, "stdin is read-only"))
            }
        }
    }

    /// Write bytes followed by a newline.
    pub fn writeln(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = self.write(data)?;
        self.write(&[b'\n'])?;
        Ok(n + 1)
    }

    /// Get the write buffer contents (memory streams only).
    pub fn get_buffer(&self) -> &[u8] {
        match &self.kind {
            StreamKind::Memory { buffer, .. } => buffer,
            _ => &[],
        }
    }

    /// Write a tree to the stream.
    ///
    /// Handles LINE, LINES, and CSTRING-structured symbols:
    /// - LINE: writes string surface + newline
    /// - LINES: writes each child LINE + newline
    /// - CSTRING-structured symbols: writes surface string without newline
    /// - Other: writes the s-expression dump
    ///
    /// Maps from C: `_t_write` (tree.c:2066).
    pub fn write_tree(&mut self, tree: &ceptr_tree::Tree, node: ceptr_tree::NodeId) -> io::Result<usize> {
        use ceptr_tree::base_defs::*;
        use ceptr_tree::semantic::semeq;

        let sym = tree.symbol(node);

        if semeq(sym, LINE) {
            // LINE: write string surface + newline
            let s = match tree.surface(node) {
                ceptr_tree::Surface::String(s) => s.clone(),
                _ => String::new(),
            };
            return self.writeln(s.as_bytes());
        }

        if semeq(sym, LINES) {
            // LINES: write each child (assumed to be LINE) + newline
            let count = tree.children(node);
            let mut total = 0;
            for i in 1..=count {
                let child = tree.child(node, i);
                let s = match tree.surface(child) {
                    ceptr_tree::Surface::String(s) => s.clone(),
                    _ => String::new(),
                };
                total += self.writeln(s.as_bytes())?;
            }
            return Ok(total);
        }

        // Default: check if it's a string-surfaced symbol, otherwise dump
        match tree.surface(node) {
            ceptr_tree::Surface::String(s) => {
                self.write(s.as_bytes())
            }
            _ => {
                // Fall back to s-expression dump
                let s = ceptr_tree::dump::dump_tree(tree, node);
                self.write(s.as_bytes())
            }
        }
    }
}

/// Find the position of a multi-byte delimiter in a buffer.
///
/// Returns the byte offset of the start of the first match, or `None`.
/// C (stream.c:143-149) matches character-by-character across `delim_len`.
fn find_delimiter(buf: &[u8], delim: &[u8]) -> Option<usize> {
    if delim.is_empty() { return None; }
    buf.windows(delim.len()).position(|w| w == delim)
}

/// Read from any byte-oriented reader until delimiter or EOF.
///
/// Supports multi-byte delimiters by buffering bytes and scanning
/// for the full delimiter sequence.
///
/// Maps from `__st_scan` (stream.c:126).
fn read_byte_stream<R: Read>(reader: &mut R, delimiter: &[u8], alive: &mut bool) -> Option<Vec<u8>> {
    let mut result = Vec::new();
    let mut byte = [0u8; 1];
    let dlen = delimiter.len();
    loop {
        match reader.read(&mut byte) {
            Ok(0) => {
                *alive = false;
                return if result.is_empty() { None } else { Some(result) };
            }
            Ok(_) => {
                result.push(byte[0]);
                // Check if result ends with the delimiter
                if result.len() >= dlen && result[result.len() - dlen..] == *delimiter {
                    result.truncate(result.len() - dlen);
                    return Some(result);
                }
            }
            Err(_) => {
                *alive = false;
                return None;
            }
        }
    }
}

/// Callback type for socket listener connections.
pub type ConnectionCallback = Box<dyn Fn(Stream) + Send + 'static>;

/// A TCP socket listener that accepts connections in a background thread.
///
/// Each accepted connection is wrapped in a [`Stream`] and passed to the
/// callback function. The listener runs until [`close`](Self::close) is called.
///
/// Maps from C: `SocketListener` / `_st_new_socket_listener` (stream.c).
pub struct SocketListener {
    /// The port we're listening on.
    pub port: u16,
    /// Flag to signal the accept thread to stop.
    alive: Arc<AtomicBool>,
    /// Handle to the accept thread.
    thread: Option<thread::JoinHandle<()>>,
}

impl SocketListener {
    /// Start listening on the given address and call `on_connect` for each
    /// accepted connection.
    ///
    /// Maps from C: `_st_new_socket_listener` (stream.c).
    pub fn new<F>(addr: &str, delimiter: u8, on_connect: F) -> io::Result<Self>
    where
        F: Fn(Stream) + Send + 'static,
    {
        let listener = TcpListener::bind(addr)?;
        let port = listener.local_addr()?.port();

        // Set non-blocking so we can check the alive flag periodically
        listener.set_nonblocking(true)?;

        let alive = Arc::new(AtomicBool::new(true));
        let alive_clone = alive.clone();

        let thread = thread::spawn(move || {
            while alive_clone.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((tcp_stream, _addr)) => {
                        // Set blocking mode for the accepted connection
                        let _ = tcp_stream.set_nonblocking(false);
                        let mut stream = Stream::new_socket(tcp_stream);
                        stream.set_delimiter(delimiter);
                        on_connect(stream);
                    }
                    Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                        // No pending connection — sleep briefly and retry
                        thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => {
                        break;
                    }
                }
            }
        });

        Ok(SocketListener {
            port,
            alive,
            thread: Some(thread),
        })
    }

    /// Stop the listener and join its thread.
    ///
    /// Maps from C: `_st_close_listener` (stream.c).
    pub fn close(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for SocketListener {
    fn drop(&mut self) {
        self.close();
    }
}

/// A threaded reader that reads from a stream in a background thread.
///
/// Reads are driven by signaling the reader to fetch one unit at a time.
/// Results are communicated via a shared buffer.
///
/// Maps from C: `_st_stream_read` thread / `_st_start_reader` (stream.c).
pub struct ThreadedReader {
    /// Shared data between the reader thread and consumer.
    shared: Arc<Mutex<ThreadedReaderShared>>,
    /// Flag to signal the reader to stop.
    alive: Arc<AtomicBool>,
    /// Handle to the reader thread.
    thread: Option<thread::JoinHandle<()>>,
}

struct ThreadedReaderShared {
    /// Data that has been read.
    buffer: Option<Vec<u8>>,
    /// Whether the underlying stream has ended.
    stream_ended: bool,
}

impl ThreadedReader {
    /// Start a threaded reader for the given stream.
    ///
    /// The reader thread blocks reading lines from the stream. Each line
    /// read becomes available via [`read`](Self::read).
    ///
    /// Maps from C: `_st_start_reader` / `_st_stream_read` (stream.c).
    pub fn new(mut stream: Stream) -> Self {
        let shared = Arc::new(Mutex::new(ThreadedReaderShared {
            buffer: None,
            stream_ended: false,
        }));
        let alive = Arc::new(AtomicBool::new(true));

        let shared_clone = shared.clone();
        let alive_clone = alive.clone();

        let thread = thread::spawn(move || {
            while alive_clone.load(Ordering::Relaxed) && stream.alive() {
                if let Some(data) = stream.read_line() {
                    let mut lock = shared_clone.lock().unwrap();
                    lock.buffer = Some(data);
                    // Wait for consumer to take it
                    drop(lock);
                    // Simple spin-wait for consumer (could use condvar for production)
                    loop {
                        if !alive_clone.load(Ordering::Relaxed) { break; }
                        let lock = shared_clone.lock().unwrap();
                        if lock.buffer.is_none() { break; }
                        drop(lock);
                        thread::sleep(std::time::Duration::from_millis(1));
                    }
                } else {
                    break;
                }
            }
            let mut lock = shared_clone.lock().unwrap();
            lock.stream_ended = true;
        });

        ThreadedReader {
            shared,
            alive,
            thread: Some(thread),
        }
    }

    /// Take the next available read result, if ready.
    ///
    /// Returns `Some(data)` if data is available, `None` if nothing yet.
    pub fn try_read(&self) -> Option<Vec<u8>> {
        let mut lock = self.shared.lock().unwrap();
        lock.buffer.take()
    }

    /// Check if the underlying stream has ended.
    pub fn stream_ended(&self) -> bool {
        let lock = self.shared.lock().unwrap();
        lock.stream_ended
    }

    /// Stop the reader thread.
    pub fn stop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for ThreadedReader {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Maps to testStreamCreate (stream_spec.h)
    #[test]
    fn test_stream_create_memory() {
        let s = Stream::new_memory(b"hello\nworld");
        assert!(s.alive());
    }

    // Maps to testStreamAlive (stream_spec.h)
    #[test]
    fn test_stream_alive_kill() {
        let mut s = Stream::new_memory(b"");
        assert!(s.alive());
        s.kill();
        assert!(!s.alive());
    }

    // Maps to testStreamScan (stream_spec.h)
    #[test]
    fn test_stream_scan() {
        let mut s = Stream::new_memory(b"hello\nworld\n");

        let line1 = s.read_line().unwrap();
        assert_eq!(line1, b"hello");

        let line2 = s.read_line().unwrap();
        assert_eq!(line2, b"world");

        let line3 = s.read_line().unwrap();
        assert_eq!(line3, b""); // trailing newline produces empty line

        // Stream exhausted
        assert!(!s.alive());
    }

    // Maps to testStreamRead (stream_spec.h)
    #[test]
    fn test_stream_read_no_trailing_newline() {
        let mut s = Stream::new_memory(b"only line");
        let line = s.read_line().unwrap();
        assert_eq!(line, b"only line");
        assert!(!s.alive());
    }

    // Maps to testStreamWrite (stream_spec.h)
    #[test]
    fn test_stream_write() {
        let mut s = Stream::new_memory(b"");
        s.write(b"hello").unwrap();
        assert_eq!(s.get_buffer(), b"hello");
        s.write(b" world").unwrap();
        assert_eq!(s.get_buffer(), b"hello world");
    }

    #[test]
    fn test_stream_close() {
        let mut s = Stream::new_memory(b"data");
        s.close();
        assert!(!s.alive());
        assert!(s.read_line().is_none());
    }

    #[test]
    fn test_stream_custom_delimiter() {
        let mut s = Stream::new_memory(b"a,b,c");
        s.set_delimiter(b',');
        assert_eq!(s.read_line().unwrap(), b"a");
        assert_eq!(s.read_line().unwrap(), b"b");
        assert_eq!(s.read_line().unwrap(), b"c");
    }

    // Maps to testStreamSocket (stream_spec.h)
    #[test]
    fn test_stream_socket_roundtrip() {
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        // Client sends data
        let client_thread = std::thread::spawn(move || {
            let mut client = std::net::TcpStream::connect(format!("127.0.0.1:{}", port)).unwrap();
            client.write_all(b"hello\nworld\n").unwrap();
            client.flush().unwrap();
        });

        // Server reads via Stream
        let (tcp_stream, _) = listener.accept().unwrap();
        let mut stream = Stream::new_socket(tcp_stream);

        let line1 = stream.read_line().unwrap();
        assert_eq!(line1, b"hello");

        let line2 = stream.read_line().unwrap();
        assert_eq!(line2, b"world");

        client_thread.join().unwrap();
    }

    // Maps to testStreamSocketListener (stream_spec.h)
    #[test]
    fn test_stream_listener_accept() {
        use std::sync::mpsc;

        let (tx, rx) = mpsc::channel();

        let mut listener = SocketListener::new("127.0.0.1:0", b'\n', move |mut stream| {
            if let Some(line) = stream.read_line() {
                tx.send(line).unwrap();
            }
        }).unwrap();

        let port = listener.port;

        // Connect and send data
        let mut client = std::net::TcpStream::connect(format!("127.0.0.1:{}", port)).unwrap();
        client.write_all(b"test message\n").unwrap();
        client.flush().unwrap();

        // Wait for the listener to process
        let received = rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        assert_eq!(received, b"test message");

        listener.close();
    }

    #[test]
    fn test_stream_socket_write() {
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        // Server accepts and writes via Stream
        let server_thread = std::thread::spawn(move || {
            let (tcp_stream, _) = listener.accept().unwrap();
            let mut stream = Stream::new_socket(tcp_stream);
            stream.writeln(b"response").unwrap();
        });

        // Client reads
        let mut client = std::net::TcpStream::connect(format!("127.0.0.1:{}", port)).unwrap();
        let mut buf = Vec::new();
        client.read_to_end(&mut buf).unwrap();
        assert_eq!(buf, b"response\n");

        server_thread.join().unwrap();
    }

    #[test]
    fn test_stream_threaded_reader() {
        let stream = Stream::new_memory(b"line1\nline2\n");
        let reader = ThreadedReader::new(stream);

        // Wait for data to become available
        let mut lines = Vec::new();
        for _ in 0..100 {
            if let Some(data) = reader.try_read() {
                lines.push(data);
                if lines.len() >= 2 { break; }
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        assert!(lines.len() >= 1, "should have read at least one line");
        assert_eq!(lines[0], b"line1");
    }

    // Maps to test_t_write (tree_spec.h) — write LINE to stream
    #[test]
    fn test_write_tree_line() {
        use ceptr_tree::base_defs::*;

        let mut t = ceptr_tree::Tree::new();
        let line = t.new_root(LINE);
        *t.surface_mut(line) = ceptr_tree::Surface::String("hello ceptr".into());

        let mut stream = Stream::new_memory(b"");
        stream.write_tree(&t, line).unwrap();

        let output = String::from_utf8_lossy(stream.get_buffer()).to_string();
        assert_eq!(output, "hello ceptr\n");
    }

    // Maps to test_t_write_lines (tree_spec.h) — write LINES to stream
    #[test]
    fn test_write_tree_lines() {
        use ceptr_tree::base_defs::*;

        let mut t = ceptr_tree::Tree::new();
        let lines = t.new_root(LINES);
        let l1 = t.new_child(lines, LINE);
        *t.surface_mut(l1) = ceptr_tree::Surface::String("line one".into());
        let l2 = t.new_child(lines, LINE);
        *t.surface_mut(l2) = ceptr_tree::Surface::String("line two".into());

        let mut stream = Stream::new_memory(b"");
        stream.write_tree(&t, lines).unwrap();

        let output = String::from_utf8_lossy(stream.get_buffer()).to_string();
        assert_eq!(output, "line one\nline two\n");
    }

    // Maps to test_t_write_string (tree_spec.h) — write CSTRING to stream
    #[test]
    fn test_write_tree_string() {
        use ceptr_tree::base_defs::*;

        let mut t = ceptr_tree::Tree::new();
        let node = t.new_root(ASCII_STR);
        *t.surface_mut(node) = ceptr_tree::Surface::String("raw string".into());

        let mut stream = Stream::new_memory(b"");
        stream.write_tree(&t, node).unwrap();

        let output = String::from_utf8_lossy(stream.get_buffer()).to_string();
        assert_eq!(output, "raw string");
    }

    // Maps to processUnblocker (process.c:36)
    #[test]
    fn test_stream_unblocker() {
        use ceptr_tree::base_defs::*;

        let mut stream = Stream::new_memory(b"data\n");

        // Set up unblocker
        stream.set_unblocker(UnblockerInfo {
            process_id: 42,
            result_symbol: LINE,
        });

        assert!(stream.unblocker.is_some());

        // Read data and take the unblocker
        let data = stream.read_line().unwrap();
        assert_eq!(data, b"data");

        let info = stream.take_unblocker().unwrap();
        assert_eq!(info.process_id, 42);
        assert!(ceptr_tree::semantic::semeq(info.result_symbol, LINE));

        // After taking, unblocker is gone
        assert!(stream.unblocker.is_none());
    }

    // S20: Stdin/Stdout stream constructors
    #[test]
    fn test_stream_stdin_stdout() {
        let stdin = Stream::new_stdin();
        assert!(stdin.alive());

        let mut stdout = Stream::new_stdout();
        assert!(stdout.alive());

        // Stdout should accept writes without error
        // (We don't actually check terminal output in tests)
        let result = stdout.write(b"");
        assert!(result.is_ok());

        // Stdin write should fail
        let mut stdin = Stream::new_stdin();
        let result = stdin.write(b"test");
        assert!(result.is_err());
    }

    /// M15: Multi-byte delimiter support (CRLF).
    ///
    /// C (stream.c:126-155): `__st_scan` supports multi-byte `st->delim`.
    #[test]
    fn test_stream_crlf_delimiter() {
        let mut s = Stream::new_memory(b"line1\r\nline2\r\n");
        s.set_delimiter_bytes(b"\r\n");

        let line1 = s.read_line().unwrap();
        assert_eq!(line1, b"line1");

        let line2 = s.read_line().unwrap();
        assert_eq!(line2, b"line2");
    }

    /// M15: Two-byte delimiter doesn't match partial.
    #[test]
    fn test_stream_multi_byte_no_partial() {
        let mut s = Stream::new_memory(b"hello\rworld\r\nend");
        s.set_delimiter_bytes(b"\r\n");

        // "\r" alone should NOT be treated as delimiter
        let line1 = s.read_line().unwrap();
        assert_eq!(line1, b"hello\rworld");

        let line2 = s.read_line().unwrap();
        assert_eq!(line2, b"end");
    }
}

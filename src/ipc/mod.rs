pub mod ipc_command;

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use byteorder::{LittleEndian, ReadBytesExt, WriteBytesExt};

use crate::error::AppError;
use crate::ipc::ipc_command::IpcCommand;

const IPC_PORT: u16 = 12863;
const MAX_FRAME_SIZE: usize = 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const CONNECT_TIMEOUT: Duration = Duration::from_millis(100);
const CONNECTION_TIMEOUT: Duration = Duration::from_millis(250);
const ACTIVATED: &[u8] = b"notepad:window:shown";

pub struct Ipc {
    handle: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}

impl Ipc {
    pub fn bind() -> io::Result<TcpListener> {
        TcpListener::bind((Ipv4Addr::LOCALHOST, IPC_PORT))
    }

    pub fn start(
        listener: TcpListener,
        mut execute: impl FnMut(IpcCommand, mpsc::Sender<()>) + Send + 'static,
    ) -> io::Result<Self> {
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let handle = thread::Builder::new()
            .name("notepad-ipc".into())
            .spawn(move || {
                while !stopped.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = serve_connection(stream, &mut execute);
                        }
                        Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => thread::park_timeout(POLL_INTERVAL),
                    }
                }
            })?;

        Ok(Self {
            handle: Some(handle),
            stop,
        })
    }

    pub fn send(command: &IpcCommand) -> Result<(), AppError> {
        send_command((Ipv4Addr::LOCALHOST, IPC_PORT).into(), command)
    }
}

impl Drop for Ipc {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}

fn send_command(address: SocketAddr, command: &IpcCommand) -> Result<(), AppError> {
    let stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)?;
    let mut connection = DeadlineStream::new(&stream);
    write_command(&mut connection, command)?;

    let mut response = [0; ACTIVATED.len()];
    connection.read_exact(&mut response)?;
    if response.as_slice() != ACTIVATED {
        return Err(io::Error::new(ErrorKind::InvalidData, "Invalid IPC acknowledgement").into());
    }
    Ok(())
}

fn write_command(mut writer: impl Write, command: &IpcCommand) -> Result<(), AppError> {
    let message = serde_json::to_vec(command)?;
    validate_size(message.len())?;
    writer.write_u32::<LittleEndian>(message.len() as u32)?;
    writer.write_all(&message)?;
    Ok(())
}

fn serve_connection(
    stream: TcpStream,
    execute: impl FnOnce(IpcCommand, mpsc::Sender<()>),
) -> Result<(), AppError> {
    let mut connection = DeadlineStream::new(&stream);
    stream.set_nonblocking(false)?;
    let command = read_command(&mut connection)?;
    let (acknowledge, acknowledged) = mpsc::channel();
    execute(command, acknowledge);
    if acknowledged.recv_timeout(connection.remaining()?).is_ok() {
        connection.write_all(ACTIVATED)?;
    }
    Ok(())
}

fn read_command(mut reader: impl Read) -> Result<IpcCommand, AppError> {
    let size = reader.read_u32::<LittleEndian>()? as usize;
    validate_size(size)?;
    let mut frame = [0; MAX_FRAME_SIZE];
    reader.read_exact(&mut frame[..size])?;
    Ok(serde_json::from_slice(&frame[..size])?)
}

fn validate_size(size: usize) -> io::Result<()> {
    if (1..=MAX_FRAME_SIZE).contains(&size) {
        Ok(())
    } else {
        Err(io::Error::new(
            ErrorKind::InvalidData,
            "Invalid IPC frame length",
        ))
    }
}

struct DeadlineStream<'a> {
    stream: &'a TcpStream,
    deadline: Instant,
}

impl<'a> DeadlineStream<'a> {
    fn new(stream: &'a TcpStream) -> Self {
        Self {
            stream,
            deadline: Instant::now() + CONNECTION_TIMEOUT,
        }
    }

    fn remaining(&self) -> io::Result<Duration> {
        // Recompute the timeout for each operation so reads, writes, and the reply share one deadline.
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            Err(ErrorKind::TimedOut.into())
        } else {
            Ok(remaining)
        }
    }
}

impl Read for DeadlineStream<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(Some(self.remaining()?))?;
        self.stream.read(buffer)
    }
}

impl Write for DeadlineStream<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(Some(self.remaining()?))?;
        self.stream.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOW_WINDOW_FRAME: &[u8] = b"\x0c\0\0\0\"ShowWindow\"";
    const TEST_TIMEOUT: Duration = Duration::from_secs(2);

    #[test]
    fn reads_and_writes_the_legacy_frame_with_short_io() {
        struct ShortWrites(Vec<u8>);
        impl Write for ShortWrites {
            fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
                let length = buffer.len().min(2);
                self.0.extend_from_slice(&buffer[..length]);
                Ok(length)
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        struct ShortReads<'a>(&'a [u8]);
        impl Read for ShortReads<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let length = buffer.len().min(2);
                self.0.read(&mut buffer[..length])
            }
        }

        let mut writer = ShortWrites(Vec::new());
        write_command(&mut writer, &IpcCommand::ShowWindow).unwrap();
        assert_eq!(writer.0, SHOW_WINDOW_FRAME);
        assert!(matches!(
            read_command(ShortReads(&writer.0)),
            Ok(IpcCommand::ShowWindow)
        ));
    }

    #[test]
    fn checks_frame_size_before_reading_body() {
        let mut largest = (MAX_FRAME_SIZE as u32).to_le_bytes().to_vec();
        largest.extend_from_slice(&SHOW_WINDOW_FRAME[4..]);
        largest.resize(4 + MAX_FRAME_SIZE, b' ');
        assert!(matches!(
            read_command(largest.as_slice()),
            Ok(IpcCommand::ShowWindow)
        ));

        for size in [0, (MAX_FRAME_SIZE + 1) as u32] {
            let header = size.to_le_bytes();
            assert!(matches!(
                read_command(header.as_slice()),
                Err(AppError::Io(error)) if error.kind() == ErrorKind::InvalidData
            ));
        }

        for length in [3, SHOW_WINDOW_FRAME.len() - 1] {
            assert!(matches!(
                read_command(&SHOW_WINDOW_FRAME[..length]),
                Err(AppError::Io(error)) if error.kind() == ErrorKind::UnexpectedEof
            ));
        }
    }

    #[test]
    fn keeps_listening_after_invalid_and_incomplete_frames() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let (commands, received) = mpsc::channel();
        let _ipc = Ipc::start(listener, move |command, acknowledge| {
            let _ = commands.send(command);
            let _ = acknowledge.send(());
        })
        .unwrap();

        let mut invalid = TcpStream::connect(address).unwrap();
        invalid.write_all(b"\x01\0\0\0?").unwrap();
        drop(invalid);

        let mut incomplete = TcpStream::connect(address).unwrap();
        incomplete.write_all(&SHOW_WINDOW_FRAME[..5]).unwrap();
        incomplete.set_read_timeout(Some(TEST_TIMEOUT)).unwrap();
        assert_eq!(incomplete.read(&mut [0]).unwrap(), 0);

        send_command(address, &IpcCommand::ShowWindow).unwrap();
        assert!(matches!(
            received.recv_timeout(TEST_TIMEOUT),
            Ok(IpcCommand::ShowWindow)
        ));
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn activation_requires_a_reply_from_a_handler() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let _ipc = Ipc::start(listener, |_, _| {}).unwrap();
        assert!(matches!(
            send_command(address, &IpcCommand::ShowWindow),
            Err(AppError::Io(error)) if error.kind() == ErrorKind::UnexpectedEof
        ));
    }

    #[test]
    fn an_unanswered_activation_obeys_the_connection_deadline() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let (pending, queued) = mpsc::channel();
        let _ipc = Ipc::start(listener, move |_, acknowledge| {
            let _ = pending.send(acknowledge);
        })
        .unwrap();

        assert!(matches!(
            send_command(address, &IpcCommand::ShowWindow),
            Err(AppError::Io(error)) if matches!(
                error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::UnexpectedEof
            )
        ));
        let _unanswered = queued.recv_timeout(TEST_TIMEOUT).unwrap();
    }

    #[test]
    fn the_read_deadline_is_shared_between_header_and_body() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut sender = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        sender.write_all(SHOW_WINDOW_FRAME).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let mut reader = DeadlineStream::new(&stream);
        assert_eq!(reader.read_u32::<LittleEndian>().unwrap(), 12);

        thread::sleep(reader.remaining().unwrap());
        assert_eq!(
            reader.read(&mut [0]).unwrap_err().kind(),
            ErrorKind::TimedOut
        );
    }

    #[test]
    fn shutdown_completes_with_a_partial_frame_connection_open() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let ipc = Ipc::start(listener, |_, _| {}).unwrap();
        let mut incomplete = TcpStream::connect(address).unwrap();
        incomplete.write_all(&SHOW_WINDOW_FRAME[..5]).unwrap();
        thread::sleep(POLL_INTERVAL * 3);

        let (stopped, joined) = mpsc::channel();
        let worker = thread::spawn(move || {
            drop(ipc);
            let _ = stopped.send(());
        });
        joined.recv_timeout(TEST_TIMEOUT).unwrap();
        worker.join().unwrap();
    }
}

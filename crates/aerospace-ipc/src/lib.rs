use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use thiserror::Error;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_BROKEN_PIPE, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE,
    INVALID_HANDLE_VALUE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

pub const SOCKET_PROTOCOL_VERSION: u32 = 1;
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Protocol version mismatch (client={client}, server={server})")]
    ProtocolMismatch { client: u32, server: u32 },
    #[error("Frame too large: {0} bytes")]
    FrameTooLarge(usize),
    #[error("Can't connect to AeroSpace server at '{pipe_name}': {source}")]
    ConnectFailed {
        pipe_name: String,
        #[source]
        source: io::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientRequest {
    pub args: Vec<String>,
    pub stdin: String,
    #[serde(rename = "windowId")]
    pub window_id: Option<u64>,
    pub workspace: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerAnswer {
    #[serde(rename = "exitCode")]
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    #[serde(rename = "serverVersionAndHash")]
    pub server_version_and_hash: String,
}

pub fn default_pipe_name() -> String {
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "default".to_string());
    let sanitized: String = user
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    format!(r"\\.\pipe\aerospace-win-{sanitized}")
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub struct PipeStream {
    handle: HANDLE,
    is_server: bool,
}

unsafe impl Send for PipeStream {}

impl PipeStream {
    pub fn connect(pipe_name: &str) -> Result<Self, IpcError> {
        let wide = to_wide_null(pipe_name);
        for attempt in 0..10 {
            let handle = unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAGS_AND_ATTRIBUTES(0),
                    None,
                )
            };
            match handle {
                Ok(h) if h != INVALID_HANDLE_VALUE => {
                    return Ok(Self {
                        handle: h,
                        is_server: false,
                    });
                }
                Ok(_) => {
                    return Err(IpcError::ConnectFailed {
                        pipe_name: pipe_name.to_string(),
                        source: io::Error::last_os_error(),
                    });
                }
                Err(_) => {
                    let err = unsafe { GetLastError() };
                    if err == ERROR_PIPE_BUSY && attempt < 9 {
                        let _ = unsafe { WaitNamedPipeW(PCWSTR(wide.as_ptr()), 500) };
                        continue;
                    }
                    return Err(IpcError::ConnectFailed {
                        pipe_name: pipe_name.to_string(),
                        source: io::Error::last_os_error(),
                    });
                }
            }
        }
        Err(IpcError::ConnectFailed {
            pipe_name: pipe_name.to_string(),
            source: io::Error::new(io::ErrorKind::TimedOut, "Named pipe busy"),
        })
    }

    pub fn client_handshake(&mut self) -> Result<(), IpcError> {
        self.write_all(&SOCKET_PROTOCOL_VERSION.to_le_bytes())?;
        self.flush()?;
        let mut buf = [0u8; 4];
        self.read_exact(&mut buf)?;
        let server_ver = u32::from_le_bytes(buf);
        if server_ver != SOCKET_PROTOCOL_VERSION {
            return Err(IpcError::ProtocolMismatch {
                client: SOCKET_PROTOCOL_VERSION,
                server: server_ver,
            });
        }
        Ok(())
    }

    pub fn server_handshake(&mut self) -> Result<(), IpcError> {
        let mut buf = [0u8; 4];
        self.read_exact(&mut buf)?;
        let client_ver = u32::from_le_bytes(buf);
        self.write_all(&SOCKET_PROTOCOL_VERSION.to_le_bytes())?;
        self.flush()?;
        if client_ver != SOCKET_PROTOCOL_VERSION {
            return Err(IpcError::ProtocolMismatch {
                client: client_ver,
                server: SOCKET_PROTOCOL_VERSION,
            });
        }
        Ok(())
    }

    pub fn write_frame<T: Serialize>(&mut self, msg: &T) -> Result<(), IpcError> {
        let bytes = serde_json::to_vec(msg)?;
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(IpcError::FrameTooLarge(bytes.len()));
        }
        let len = bytes.len() as u32;
        self.write_all(&len.to_le_bytes())?;
        self.write_all(&bytes)?;
        self.flush()?;
        Ok(())
    }

    pub fn read_frame<T: for<'de> Deserialize<'de>>(&mut self) -> Result<T, IpcError> {
        let mut len_buf = [0u8; 4];
        self.read_exact(&mut len_buf)?;
        let len = u32::from_le_bytes(len_buf) as usize;
        if len > MAX_FRAME_BYTES {
            return Err(IpcError::FrameTooLarge(len));
        }
        let mut payload = vec![0u8; len];
        self.read_exact(&mut payload)?;
        let val = serde_json::from_slice(&payload)?;
        Ok(val)
    }

    pub fn read_raw_frame(&mut self) -> Result<Vec<u8>, IpcError> {
        let mut len_buf = [0u8; 4];
        self.read_exact(&mut len_buf)?;
        let len = u32::from_le_bytes(len_buf) as usize;
        if len > MAX_FRAME_BYTES {
            return Err(IpcError::FrameTooLarge(len));
        }
        let mut payload = vec![0u8; len];
        self.read_exact(&mut payload)?;
        Ok(payload)
    }
}

impl Read for PipeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut read_bytes = 0u32;
        let res = unsafe { ReadFile(self.handle, Some(buf), Some(&mut read_bytes), None) };
        match res {
            Ok(()) => Ok(read_bytes as usize),
            Err(_) => {
                let err = unsafe { GetLastError() };
                if err == ERROR_BROKEN_PIPE {
                    Ok(0)
                } else {
                    Err(io::Error::last_os_error())
                }
            }
        }
    }
}

impl Write for PipeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut written = 0u32;
        let res = unsafe { WriteFile(self.handle, Some(buf), Some(&mut written), None) };
        match res {
            Ok(()) => Ok(written as usize),
            Err(_) => Err(io::Error::last_os_error()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = unsafe { FlushFileBuffers(self.handle) };
        Ok(())
    }
}

impl Drop for PipeStream {
    fn drop(&mut self) {
        unsafe {
            if self.is_server {
                let _ = FlushFileBuffers(self.handle);
                let _ = DisconnectNamedPipe(self.handle);
            }
            let _ = CloseHandle(self.handle);
        }
    }
}

pub struct PipeListener {
    pipe_name: String,
    wide_name: Vec<u16>,
}

impl PipeListener {
    pub fn new(pipe_name: impl Into<String>) -> Self {
        let pipe_name = pipe_name.into();
        let wide_name = to_wide_null(&pipe_name);
        Self {
            pipe_name,
            wide_name,
        }
    }

    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    /// Blocks until a client connects to a fresh instance of this Named Pipe.
    pub fn accept(&self) -> Result<PipeStream, IpcError> {
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(self.wide_name.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                65536,
                65536,
                0,
                None,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(IpcError::Io(io::Error::last_os_error()));
        }

        let conn_res = unsafe { ConnectNamedPipe(handle, None) };
        if conn_res.is_err() {
            let err = unsafe { GetLastError() };
            if err != ERROR_PIPE_CONNECTED {
                unsafe {
                    let _ = CloseHandle(handle);
                }
                return Err(IpcError::Io(io::Error::last_os_error()));
            }
        }

        Ok(PipeStream {
            handle,
            is_server: true,
        })
    }
}

pub fn send_request(pipe_name: &str, req: &ClientRequest) -> Result<ServerAnswer, IpcError> {
    let mut stream = PipeStream::connect(pipe_name)?;
    stream.client_handshake()?;
    stream.write_frame(req)?;
    stream.read_frame()
}

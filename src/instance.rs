use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{Listener, ListenerOptions, Name, Stream};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::command_line::OpenRequest;

const PROTOCOL_VERSION: u32 = 1;
const MESSAGE_LIMIT: u64 = 64 * 1024;
const ACCEPTED: &str = "ok";
const REPLY_LIMIT: u64 = 64;
const ANSWER_DEADLINE: Duration = Duration::from_secs(2);
const STARTUP_WAIT: Duration = Duration::from_secs(5);
const RETRY_INTERVAL: Duration = Duration::from_millis(50);
const NAME_PREFIX: &str = "gitkrab";
const DIGEST_BYTES: usize = 8;
const LOCK_FILE: &str = "instance.lock";
#[cfg(unix)]
const SOCKET_FILE: &str = "instance.sock";
#[cfg(unix)]
const SOCKET_PATH_LIMIT: usize = 100;
#[cfg(unix)]
const RUNTIME_DIRECTORY_VARIABLE: &str = "XDG_RUNTIME_DIR";
#[cfg(unix)]
const OWNER_ONLY: u32 = 0o600;
#[cfg(unix)]
const PRIVATE_FOLDER_MODE: u32 = 0o700;
#[cfg(unix)]
const PERMISSION_BITS: u32 = 0o777;

#[derive(Serialize, Deserialize)]
struct Message {
    version: u32,
    repository: Option<String>,
}

pub fn encode(request: &OpenRequest) -> String {
    let message = Message {
        version: PROTOCOL_VERSION,
        repository: request
            .repository
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
    };
    let mut line = serde_json::to_string(&message).unwrap_or_default();
    line.push('\n');
    line
}

pub fn decode(line: &str) -> Option<OpenRequest> {
    let message: Message = serde_json::from_str(line.trim_end()).ok()?;
    if message.version != PROTOCOL_VERSION {
        return None;
    }
    let repository = match message.repository {
        Some(path) if Path::new(&path).is_absolute() => Some(PathBuf::from(path)),
        Some(_) => return None,
        None => None,
    };
    Some(OpenRequest { repository })
}

fn digest_of(directory: &Path) -> String {
    let digest = Sha256::digest(directory.as_os_str().as_encoded_bytes());
    digest
        .iter()
        .take(DIGEST_BYTES)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(unix)]
pub fn private_folder(temporary_directory: &Path, user: u32) -> PathBuf {
    temporary_directory.join(format!("{NAME_PREFIX}-{user}"))
}

#[cfg(unix)]
pub fn socket_candidates(
    config_directory: &Path,
    runtime_directory: Option<&Path>,
    private_folder: &Path,
) -> Vec<PathBuf> {
    let file_name = format!("{NAME_PREFIX}-{}.sock", digest_of(config_directory));
    runtime_directory
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(&file_name))
        .into_iter()
        .chain([
            config_directory.join(SOCKET_FILE),
            private_folder.join(&file_name),
        ])
        .filter(|path| path.as_os_str().len() <= SOCKET_PATH_LIMIT)
        .collect()
}

fn read_line_within(stream: Stream, limit: u64, deadline: Duration) -> Option<(String, Stream)> {
    #[cfg(unix)]
    stream.set_recv_timeout(Some(deadline)).ok();
    let (sender, received) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let read = BufReader::new(&stream).take(limit).read_line(&mut line);
        sender.send(read.ok().map(|_| (line, stream))).ok();
    });
    received.recv_timeout(deadline).ok().flatten()
}

pub enum HandOver {
    Delivered,
    Refused,
    NoInstance(io::Error),
}

pub enum Claim {
    Owned(Instance),
    HandedOver,
    Refused,
}

pub struct Channel {
    lock: PathBuf,
    #[cfg(unix)]
    sockets: Vec<PathBuf>,
    #[cfg(unix)]
    private_folder: PathBuf,
    #[cfg(windows)]
    pipe: String,
}

impl Channel {
    pub fn for_config_directory(config_directory: &Path) -> Self {
        let directory =
            std::path::absolute(config_directory).unwrap_or_else(|_| config_directory.into());
        #[cfg(unix)]
        {
            let runtime = std::env::var_os(RUNTIME_DIRECTORY_VARIABLE);
            Self::in_directory(&directory, runtime.as_deref().map(Path::new))
        }
        #[cfg(windows)]
        {
            Self {
                lock: directory.join(LOCK_FILE),
                pipe: format!(
                    "{NAME_PREFIX}-{}-{}",
                    windows_user::session_id(),
                    digest_of(&directory)
                ),
            }
        }
    }

    #[cfg(unix)]
    fn in_directory(directory: &Path, runtime_directory: Option<&Path>) -> Self {
        let private_folder = private_folder(&std::env::temp_dir(), current_user());
        Self {
            lock: directory.join(LOCK_FILE),
            sockets: socket_candidates(directory, runtime_directory, &private_folder),
            private_folder,
        }
    }

    #[cfg(unix)]
    fn published_socket(&self) -> io::Result<PathBuf> {
        use std::os::unix::ffi::OsStrExt;
        let published = std::fs::read(&self.lock)?;
        if published.is_empty() {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(PathBuf::from(std::ffi::OsStr::from_bytes(&published)))
    }

    #[cfg(unix)]
    fn connect(&self) -> io::Result<Stream> {
        let socket = self.published_socket()?;
        ensure_own_socket(&socket)?;
        let stream = Stream::connect(socket_name(&socket)?)?;
        ensure_peer_is_current_user(&stream)?;
        Ok(stream)
    }

    #[cfg(windows)]
    fn pipe_name(&self) -> io::Result<Name<'_>> {
        use interprocess::local_socket::GenericNamespaced;
        self.pipe.as_str().to_ns_name::<GenericNamespaced>()
    }

    #[cfg(windows)]
    fn connect(&self) -> io::Result<Stream> {
        let stream = Stream::connect(self.pipe_name()?)?;
        windows_user::ensure_same_user(&stream)?;
        Ok(stream)
    }

    pub fn hand_over(&self, request: &OpenRequest) -> HandOver {
        let stream = match self.connect() {
            Ok(stream) => stream,
            Err(error) => return HandOver::NoInstance(error),
        };
        let sent = (&stream)
            .write_all(encode(request).as_bytes())
            .and_then(|()| (&stream).flush());
        if sent.is_err() {
            return HandOver::Refused;
        }
        match read_line_within(stream, REPLY_LIMIT, ANSWER_DEADLINE) {
            Some((reply, _)) if reply.trim_end() == ACCEPTED => HandOver::Delivered,
            _ => HandOver::Refused,
        }
    }

    pub fn claim(&self, request: &OpenRequest) -> io::Result<Claim> {
        if let Some(directory) = self.lock.parent() {
            std::fs::create_dir_all(directory)?;
        }
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&self.lock)?;
        match lock.try_lock() {
            Ok(()) => self.listen(lock).map(Claim::Owned),
            Err(TryLockError::WouldBlock) => self.hand_over_once_listening(request),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    #[cfg(unix)]
    fn listen(&self, lock: File) -> io::Result<Instance> {
        let mut failure = io::Error::from(io::ErrorKind::NotFound);
        for socket in &self.sockets {
            let in_private_folder = socket.parent() == Some(self.private_folder.as_path());
            let bound = if in_private_folder {
                prepare_private_folder(&self.private_folder).and_then(|()| bind_socket(socket))
            } else {
                bind_socket(socket)
            };
            match bound {
                Ok(listener) => {
                    publish_socket(&lock, socket)?;
                    return Ok(Instance {
                        listener,
                        _lock: lock,
                    });
                }
                Err(error) => failure = error,
            }
        }
        Err(failure)
    }

    #[cfg(windows)]
    fn listen(&self, lock: File) -> io::Result<Instance> {
        use interprocess::os::windows::local_socket::ListenerOptionsExt;
        let listener = ListenerOptions::new()
            .name(self.pipe_name()?)
            .security_descriptor(windows_user::owner_only_descriptor()?)
            .create_sync()?;
        Ok(Instance {
            listener,
            _lock: lock,
        })
    }

    fn hand_over_once_listening(&self, request: &OpenRequest) -> io::Result<Claim> {
        let started = Instant::now();
        loop {
            match self.hand_over(request) {
                HandOver::Delivered => return Ok(Claim::HandedOver),
                HandOver::Refused => return Ok(Claim::Refused),
                HandOver::NoInstance(error) if started.elapsed() >= STARTUP_WAIT => {
                    return Err(error);
                }
                HandOver::NoInstance(_) => std::thread::sleep(RETRY_INTERVAL),
            }
        }
    }
}

#[cfg(unix)]
fn socket_name(socket: &Path) -> io::Result<Name<'_>> {
    use interprocess::local_socket::GenericFilePath;
    socket.to_fs_name::<GenericFilePath>()
}

#[cfg(unix)]
fn current_user() -> u32 {
    unsafe { libc::geteuid() }
}

#[cfg(unix)]
fn refused(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

#[cfg(unix)]
fn is_own_socket(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    metadata.file_type().is_socket() && metadata.uid() == current_user()
}

#[cfg(unix)]
fn ensure_own_socket(socket: &Path) -> io::Result<()> {
    if is_own_socket(&std::fs::symlink_metadata(socket)?) {
        Ok(())
    } else {
        Err(refused(format!(
            "{} is not a socket of the current user",
            socket.display()
        )))
    }
}

#[cfg(unix)]
fn ensure_peer_is_current_user(stream: &Stream) -> io::Result<()> {
    match stream.peer_creds()?.euid() {
        Some(user) if user == current_user() => Ok(()),
        _ => Err(refused(
            "the process behind the socket belongs to another user".to_string(),
        )),
    }
}

#[cfg(unix)]
fn prepare_private_folder(folder: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    match std::fs::DirBuilder::new()
        .mode(PRIVATE_FOLDER_MODE)
        .create(folder)
    {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    let metadata = std::fs::symlink_metadata(folder)?;
    let private = metadata.is_dir()
        && metadata.uid() == current_user()
        && metadata.mode() & PERMISSION_BITS == PRIVATE_FOLDER_MODE;
    if private {
        Ok(())
    } else {
        Err(refused(format!(
            "{} is not a private folder of the current user",
            folder.display()
        )))
    }
}

#[cfg(unix)]
fn bind_socket(socket: &Path) -> io::Result<Listener> {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::symlink_metadata(socket) {
        Ok(metadata) if is_own_socket(&metadata) => std::fs::remove_file(socket)?,
        Ok(_) => {
            return Err(refused(format!(
                "{} is not a socket of the current user",
                socket.display()
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = ListenerOptions::new()
        .name(socket_name(socket)?)
        .create_sync()?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(OWNER_ONLY))?;
    Ok(listener)
}

#[cfg(unix)]
fn publish_socket(lock: &File, socket: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::FileExt;
    lock.set_len(0)?;
    lock.write_all_at(socket.as_os_str().as_bytes(), 0)
}

pub struct Instance {
    listener: Listener,
    _lock: File,
}

impl Instance {
    pub fn accept_in_background(self) -> async_channel::Receiver<OpenRequest> {
        let (sender, received) = async_channel::unbounded();
        std::thread::Builder::new()
            .name("open-requests".to_string())
            .spawn(move || {
                self.serve(move |request| {
                    sender.send_blocking(request).ok();
                })
            })
            .ok();
        received
    }

    pub fn serve(self, deliver: impl Fn(OpenRequest) + Clone + Send + 'static) {
        for connection in self.listener.incoming() {
            let Ok(connection) = connection else {
                std::thread::sleep(RETRY_INTERVAL);
                continue;
            };
            let deliver = deliver.clone();
            std::thread::spawn(move || {
                if let Some(request) = receive(connection) {
                    deliver(request);
                }
            });
        }
    }
}

fn receive(connection: Stream) -> Option<OpenRequest> {
    let (line, connection) = read_line_within(connection, MESSAGE_LIMIT, ANSWER_DEADLINE)?;
    let request = decode(&line)?;
    let mut answer = &connection;
    answer
        .write_all(format!("{ACCEPTED}\n").as_bytes())
        .and_then(|()| answer.flush())
        .ok();
    Some(request)
}

#[cfg(windows)]
mod windows_user {
    use std::io;

    use interprocess::local_socket::Stream;
    use interprocess::local_socket::prelude::*;
    use interprocess::os::windows::security_descriptor::SecurityDescriptor;
    use widestring::{U16CStr, U16CString};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    pub fn session_id() -> u32 {
        let mut session = 0;
        unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) };
        session
    }

    pub fn owner_only_descriptor() -> io::Result<SecurityDescriptor> {
        let user = user_of(unsafe { GetCurrentProcess() })?;
        let description =
            U16CString::from_str(format!("D:P(A;;GA;;;{user})")).map_err(io::Error::other)?;
        SecurityDescriptor::deserialize(&description)
    }

    pub fn ensure_same_user(stream: &Stream) -> io::Result<()> {
        let server = stream
            .peer_creds()?
            .pid()
            .ok_or_else(|| io::Error::other("the pipe server has no process id"))?;
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, server) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = OwnedHandle(process);
        if user_of(process.0)? == user_of(unsafe { GetCurrentProcess() })? {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the pipe belongs to another user",
            ))
        }
    }

    fn user_of(process: HANDLE) -> io::Result<String> {
        let mut token: HANDLE = std::ptr::null_mut();
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle(token);
        let mut size = 0u32;
        unsafe { GetTokenInformation(token.0, TokenUser, std::ptr::null_mut(), 0, &mut size) };
        let mut buffer = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        let filled = unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                size,
                &mut size,
            )
        };
        if filled == 0 {
            return Err(io::Error::last_os_error());
        }
        let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
        let mut text = std::ptr::null_mut();
        if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let sid = unsafe { U16CStr::from_ptr_str(text) }.to_string_lossy();
        unsafe { LocalFree(text.cast()) };
        Ok(sid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(path: Option<&str>) -> OpenRequest {
        OpenRequest {
            repository: path.map(PathBuf::from),
        }
    }

    #[test]
    fn a_request_survives_encoding_as_one_line() {
        for sent in [
            request(None),
            request(Some("/home/dev/repos/demo")),
            request(Some("/home/dev/odd name/with\nnewline \"quoted\" \u{e9}")),
        ] {
            let line = encode(&sent);

            assert!(line.ends_with('\n'));
            assert_eq!(line.matches('\n').count(), 1);
            assert_eq!(decode(&line), Some(sent));
        }
    }

    #[test]
    fn ignores_malformed_or_foreign_messages() {
        for line in [
            "",
            "open /home/dev/repos/demo\n",
            "{\"version\":2,\"repository\":\"/home/dev/repos/demo\"}\n",
            "{\"version\":1,\"repository\":\"relative/path\"}\n",
            "{\"version\":1,\"repository\":42}\n",
            "{\"repository\":\"/home/dev/repos/demo\"}\n",
        ] {
            assert_eq!(decode(line), None, "{line:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn prefers_the_runtime_directory_then_the_settings_folder_then_the_temporary_folder() {
        let config = Path::new("/home/ada/.config/gitkrab");
        let runtime = Path::new("/run/user/1000");
        let private = private_folder(Path::new("/tmp"), 1000);
        let temporary = private.as_path();
        let long = PathBuf::from(format!("/run/{}", "x".repeat(120)));

        let usual = socket_candidates(config, Some(runtime), temporary);
        let without_runtime = socket_candidates(config, None, temporary);
        let relative_runtime = socket_candidates(config, Some(Path::new("run")), temporary);
        let long_runtime = socket_candidates(config, Some(&long), temporary);
        let long_config = socket_candidates(&long, Some(runtime), temporary);

        assert_eq!(usual.len(), 3);
        assert_eq!(usual[0].parent(), Some(runtime));
        assert_eq!(usual[1], config.join(SOCKET_FILE));
        assert_eq!(usual[2].parent(), Some(temporary));
        assert_eq!(without_runtime, usual[1..]);
        assert_eq!(relative_runtime, usual[1..]);
        assert_eq!(long_runtime, usual[1..]);
        assert_eq!(long_config.len(), 2);
        assert!(
            long_config
                .iter()
                .all(|path| path.as_os_str().len() <= SOCKET_PATH_LIMIT)
        );
    }

    #[cfg(unix)]
    #[test]
    fn names_the_socket_after_the_settings_folder() {
        let runtime = Path::new("/run/user/1000");
        let private = private_folder(Path::new("/tmp"), 1000);
        let temporary = private.as_path();
        let work = socket_candidates(
            Path::new("/home/ada/.config/gitkrab"),
            Some(runtime),
            temporary,
        );
        let lane = socket_candidates(Path::new("/tmp/lane/config"), Some(runtime), temporary);

        assert_ne!(work[0], lane[0]);
        assert_ne!(work[2], lane[2]);
    }

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new(name: &str) -> Self {
            let directory =
                std::env::temp_dir().join(format!("gitkrab-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&directory).ok();
            std::fs::create_dir_all(&directory).unwrap();
            Self(directory)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn serving(instance: Instance) -> mpsc::Receiver<OpenRequest> {
        let (sender, received) = mpsc::channel();
        std::thread::spawn(move || {
            instance.serve(move |request| {
                sender.send(request).ok();
            })
        });
        received
    }

    fn delivered(handed: HandOver) -> bool {
        matches!(handed, HandOver::Delivered)
    }

    #[test]
    fn a_second_launch_hands_its_request_to_the_running_instance() {
        let directory = TestDirectory::new("instance-round-trip");
        let first = Channel::for_config_directory(&directory.0);
        let second = Channel::for_config_directory(&directory.0);
        let sent = request(Some("/home/dev/repos/demo"));

        let Ok(Claim::Owned(instance)) = first.claim(&request(None)) else {
            panic!("the first launch must own the channel");
        };
        let received = serving(instance);
        let handed = second.hand_over(&sent);
        let claimed_again = matches!(second.claim(&sent), Ok(Claim::HandedOver));

        assert!(delivered(handed));
        assert!(claimed_again);
        assert_eq!(received.recv_timeout(STARTUP_WAIT), Ok(sent.clone()));
        assert_eq!(received.recv_timeout(STARTUP_WAIT), Ok(sent));
    }

    #[cfg(unix)]
    #[test]
    fn finds_the_running_instance_whatever_runtime_directory_the_launch_sees() {
        let directory = TestDirectory::new("instance-runtime");
        let runtime = directory.0.join("run");
        std::fs::create_dir_all(&runtime).unwrap();
        let owner = Channel::in_directory(&directory.0, Some(&runtime));
        let elsewhere = Channel::in_directory(&directory.0, Some(Path::new("/nowhere/run")));
        let without = Channel::in_directory(&directory.0, None);

        let Ok(Claim::Owned(instance)) = owner.claim(&request(None)) else {
            panic!("the first launch must own the channel");
        };
        let received = serving(instance);

        assert!(delivered(elsewhere.hand_over(&request(Some("/a")))));
        assert!(delivered(without.hand_over(&request(Some("/b")))));
        assert_eq!(received.recv_timeout(STARTUP_WAIT), Ok(request(Some("/a"))));
        assert_eq!(received.recv_timeout(STARTUP_WAIT), Ok(request(Some("/b"))));
        assert_eq!(
            owner.published_socket().unwrap().parent(),
            Some(runtime.as_path())
        );
    }

    #[test]
    fn a_running_instance_that_does_not_answer_refuses_the_request() {
        let directory = TestDirectory::new("instance-silent");
        let channel = Channel::for_config_directory(&directory.0);
        let Ok(Claim::Owned(instance)) = channel.claim(&request(None)) else {
            panic!("the first launch must own the channel");
        };
        std::thread::spawn(move || {
            let mut kept = Vec::new();
            for connection in instance.listener.incoming().flatten() {
                kept.push(connection);
            }
        });

        let handed = channel.hand_over(&request(None));

        assert!(matches!(handed, HandOver::Refused));
    }

    #[cfg(unix)]
    fn refuses_connections_within(socket: &Path, patience: Duration) -> bool {
        let started = Instant::now();
        loop {
            let refused = std::os::unix::net::UnixStream::connect(socket)
                .is_err_and(|error| error.kind() == io::ErrorKind::ConnectionRefused);
            if refused || started.elapsed() >= patience {
                return refused;
            }
            std::thread::sleep(RETRY_INTERVAL);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_socket_left_behind_by_a_crashed_instance_is_replaced() {
        let directory = TestDirectory::new("instance-stale");
        let channel = Channel::in_directory(&directory.0, None);
        let socket = channel.sockets[0].clone();
        let crashed = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        drop(crashed);
        let lock = File::create(&channel.lock).unwrap();
        publish_socket(&lock, &socket).unwrap();
        drop(lock);

        let refused = refuses_connections_within(&socket, STARTUP_WAIT);
        let handed = channel.hand_over(&request(None));
        let claimed = channel.claim(&request(None));

        assert!(refused);
        assert!(matches!(handed, HandOver::NoInstance(_)));
        let Ok(Claim::Owned(instance)) = claimed else {
            panic!("the launch must take over the stale socket");
        };
        let received = serving(instance);
        assert!(delivered(channel.hand_over(&request(None))));
        assert_eq!(received.recv_timeout(STARTUP_WAIT), Ok(request(None)));
    }

    #[cfg(unix)]
    #[test]
    fn keeps_the_temporary_socket_in_a_folder_of_the_user() {
        assert_eq!(
            private_folder(Path::new("/tmp"), 1000),
            Path::new("/tmp/gitkrab-1000")
        );
    }

    #[cfg(unix)]
    #[test]
    fn uses_only_a_private_folder_of_the_current_user() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let directory = TestDirectory::new("instance-private-folder");
        let private = directory.0.join("private");
        let linked = directory.0.join("linked");
        std::os::unix::fs::symlink(&private, &linked).unwrap();

        let prepared = prepare_private_folder(&private);
        let mode = std::fs::metadata(&private).unwrap().mode() & PERMISSION_BITS;
        let through_a_link = prepare_private_folder(&linked);
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o755)).unwrap();
        let opened_to_others = prepare_private_folder(&private);

        assert!(prepared.is_ok());
        assert_eq!(mode, PRIVATE_FOLDER_MODE);
        assert!(through_a_link.is_err());
        assert!(opened_to_others.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn hands_nothing_to_a_published_path_that_is_not_its_own_socket() {
        let directory = TestDirectory::new("instance-foreign-path");
        let channel = Channel::in_directory(&directory.0, None);
        let Ok(Claim::Owned(instance)) = channel.claim(&request(None)) else {
            panic!("the first launch must own the channel");
        };
        let received = serving(instance);
        let socket = channel.published_socket().unwrap();
        let linked = directory.0.join("linked.sock");
        std::os::unix::fs::symlink(&socket, &linked).unwrap();
        let plain = directory.0.join("plain.sock");
        std::fs::write(&plain, "").unwrap();

        let mut handed = Vec::new();
        for published in [&linked, &plain] {
            std::fs::write(&channel.lock, published.as_os_str().as_encoded_bytes()).unwrap();
            handed.push(channel.hand_over(&request(Some("/secret"))));
        }

        assert!(
            handed
                .iter()
                .all(|handed| matches!(handed, HandOver::NoInstance(_)))
        );
        assert!(received.recv_timeout(RETRY_INTERVAL).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn never_replaces_a_file_that_is_not_its_own_socket() {
        let directory = TestDirectory::new("instance-foreign-file");
        let socket = directory.0.join(SOCKET_FILE);
        std::fs::write(&socket, "kept").unwrap();

        let bound = bind_socket(&socket);

        assert!(bound.is_err());
        assert_eq!(std::fs::read_to_string(&socket).unwrap(), "kept");
    }

    #[test]
    fn answers_launches_before_anything_reads_the_requests() {
        let directory = TestDirectory::new("instance-early-answer");
        let channel = Channel::for_config_directory(&directory.0);
        let Ok(Claim::Owned(instance)) = channel.claim(&request(None)) else {
            panic!("the first launch must own the channel");
        };
        let requests = instance.accept_in_background();

        let handed = channel.hand_over(&request(Some("/early")));

        assert!(delivered(handed));
        assert_eq!(requests.recv_blocking(), Ok(request(Some("/early"))));
    }
}

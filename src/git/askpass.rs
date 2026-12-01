use std::hash::{BuildHasher, RandomState};
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::mpsc;
use std::time::SystemTime;

const ADDRESS_VARIABLE: &str = "GITRSUI_ASKPASS_ADDRESS";
const TOKEN_VARIABLE: &str = "GITRSUI_ASKPASS_TOKEN";
const LOOPBACK: &str = "127.0.0.1:0";
const ANSWERED: char = '+';
const HELPER_SUCCESS: i32 = 0;
const HELPER_FAILURE: i32 = 1;

static ENDPOINT: OnceLock<Endpoint> = OnceLock::new();

#[derive(Clone, Debug)]
struct Endpoint {
    address: SocketAddr,
    token: String,
}

pub struct PromptRequest {
    pub prompt: String,
    reply: mpsc::Sender<String>,
}

impl PromptRequest {
    pub fn answer(self, answer: String) {
        let _ = self.reply.send(answer);
    }

    pub fn is_secret(&self) -> bool {
        !self.is_confirmation()
            && !self
                .prompt
                .trim_start()
                .to_lowercase()
                .starts_with("username")
    }

    pub fn is_confirmation(&self) -> bool {
        self.prompt.contains("(yes/no")
    }
}

pub fn start() -> Option<async_channel::Receiver<PromptRequest>> {
    let (endpoint, requests) = listen().ok()?;
    ENDPOINT.set(endpoint).ok()?;
    Some(requests)
}

pub fn allow_prompts(command: &mut Command) {
    let (Some(endpoint), Ok(helper)) = (ENDPOINT.get(), std::env::current_exe()) else {
        return;
    };
    command
        .env("GIT_ASKPASS", &helper)
        .env("SSH_ASKPASS", &helper)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env(ADDRESS_VARIABLE, endpoint.address.to_string())
        .env(TOKEN_VARIABLE, &endpoint.token);
}

pub fn forbid_prompts(command: &mut Command) {
    command
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .env("SSH_ASKPASS_REQUIRE", "never");
}

pub fn run_as_helper() -> Option<i32> {
    let address = std::env::var(ADDRESS_VARIABLE).ok()?;
    let token = std::env::var(TOKEN_VARIABLE).ok()?;
    let prompt = std::env::args().nth(1)?;
    let endpoint = Endpoint {
        address: address.parse().ok()?,
        token,
    };
    Some(match ask(&endpoint, &prompt) {
        Some(answer) => {
            println!("{answer}");
            HELPER_SUCCESS
        }
        None => HELPER_FAILURE,
    })
}

fn listen() -> std::io::Result<(Endpoint, async_channel::Receiver<PromptRequest>)> {
    let listener = TcpListener::bind(LOOPBACK)?;
    let endpoint = Endpoint {
        address: listener.local_addr()?,
        token: random_token(),
    };
    let (sender, requests) = async_channel::unbounded();
    let token = endpoint.token.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let token = token.clone();
            let sender = sender.clone();
            std::thread::spawn(move || serve(stream, &token, &sender));
        }
    });
    Ok((endpoint, requests))
}

fn serve(mut stream: TcpStream, token: &str, requests: &async_channel::Sender<PromptRequest>) {
    let mut message = String::new();
    if stream.read_to_string(&mut message).is_err() {
        return;
    }
    let Some((received_token, prompt)) = message.split_once('\n') else {
        return;
    };
    if received_token != token {
        return;
    }
    let (reply, answer) = mpsc::channel();
    let request = PromptRequest {
        prompt: prompt.trim().to_string(),
        reply,
    };
    if requests.send_blocking(request).is_err() {
        return;
    }
    if let Ok(answer) = answer.recv() {
        let _ = stream.write_all(format!("{ANSWERED}{answer}").as_bytes());
    }
}

fn ask(endpoint: &Endpoint, prompt: &str) -> Option<String> {
    let mut stream = TcpStream::connect(endpoint.address).ok()?;
    stream
        .write_all(format!("{}\n{prompt}", endpoint.token).as_bytes())
        .ok()?;
    stream.shutdown(Shutdown::Write).ok()?;
    let mut response = String::new();
    stream.read_to_string(&mut response).ok()?;
    response.strip_prefix(ANSWERED).map(str::to_string)
}

fn random_token() -> String {
    let first = RandomState::new().hash_one(std::process::id());
    let second = RandomState::new().hash_one(SystemTime::now());
    format!("{first:016x}{second:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer_next(requests: &async_channel::Receiver<PromptRequest>, answer: Option<&str>) {
        let request = requests.recv_blocking().unwrap();
        match answer {
            Some(answer) => request.answer(answer.to_string()),
            None => drop(request),
        }
    }

    #[test]
    fn returns_the_answer_typed_by_the_user() {
        let (endpoint, requests) = listen().unwrap();
        let asking = endpoint.clone();
        let helper = std::thread::spawn(move || ask(&asking, "Password for 'https://host': "));

        let request = requests.recv_blocking().unwrap();
        assert_eq!(request.prompt, "Password for 'https://host':");
        assert!(request.is_secret());
        assert!(!request.is_confirmation());
        request.answer("s3cret with spaces".to_string());

        assert_eq!(
            helper.join().unwrap().as_deref(),
            Some("s3cret with spaces")
        );
    }

    #[test]
    fn fails_when_the_prompt_is_dismissed() {
        let (endpoint, requests) = listen().unwrap();
        let helper = std::thread::spawn(move || ask(&endpoint, "Username for 'https://host': "));

        answer_next(&requests, None);

        assert_eq!(helper.join().unwrap(), None);
    }

    #[test]
    fn accepts_an_empty_answer() {
        let (endpoint, requests) = listen().unwrap();
        let helper = std::thread::spawn(move || ask(&endpoint, "Username: "));

        answer_next(&requests, Some(""));

        assert_eq!(helper.join().unwrap().as_deref(), Some(""));
    }

    #[test]
    fn ignores_clients_without_the_token() {
        let (endpoint, requests) = listen().unwrap();
        let intruder = Endpoint {
            address: endpoint.address,
            token: "guess".to_string(),
        };

        assert_eq!(ask(&intruder, "Password: "), None);
        assert!(requests.is_empty());
    }

    #[test]
    fn masks_every_answer_except_user_names() {
        let request = |prompt: &str| PromptRequest {
            prompt: prompt.to_string(),
            reply: mpsc::channel().0,
        };

        assert!(!request("Username for 'https://host': ").is_secret());
        assert!(request("Password for 'https://ada@host': ").is_secret());
        assert!(request("Enter PIN for ED25519-SK key /home/ada/.ssh/id_ed25519_sk: ").is_secret());
        assert!(request("Mot de passe : ").is_secret());
        assert!(request("Verification code: ").is_secret());
    }

    #[test]
    fn recognizes_host_confirmations() {
        let (reply, _answer) = mpsc::channel();
        let request = PromptRequest {
            prompt: "The authenticity of host 'example.com' can't be established.\nAre you sure you want to continue connecting (yes/no/[fingerprint])?".to_string(),
            reply,
        };

        assert!(request.is_confirmation());
        assert!(!request.is_secret());
    }

    #[test]
    fn generates_distinct_tokens() {
        assert_ne!(random_token(), random_token());
        assert_eq!(random_token().len(), 32);
    }
}

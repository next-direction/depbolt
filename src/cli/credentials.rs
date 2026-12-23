use std::env;
use std::io::{self, IsTerminal, Read, Write};
use std::process::{Command, Stdio};

use super::CliError;
use crate::project;
use crate::registry::{self, ZotClient, distribution};

pub(super) fn run(command: &str, args: &[String]) -> Result<(), CliError> {
    let invalid = CliError::InvalidRegistryArguments;
    let mut args = args.iter().map(String::as_str);
    let mut user = None;
    let mut registry = None;
    let mut selected = None;
    let mut stdin = false;

    while let Some(flag) = args.next() {
        match flag {
            "--signing-key" if command == "publish" && selected.is_none() => {
                selected = Some(
                    args.next()
                        .filter(|key| registry::valid_sha256_hex(key))
                        .ok_or(CliError::InvalidRegistryArguments)?,
                )
            }
            "--username" if user.is_none() => {
                user = Some(args.next().ok_or(CliError::InvalidRegistryArguments)?)
            }
            "--registry" if registry.is_none() => {
                registry = Some(args.next().ok_or(CliError::InvalidRegistryArguments)?)
            }
            "--password-stdin" if !stdin && command != "logout" => stdin = true,
            _ => return Err(invalid),
        }
    }

    let Some(user) = user else {
        return Err(invalid);
    };

    if !user.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !user
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
        || (command == "login" && !stdin)
    {
        return Err(invalid);
    }

    let url = registry.unwrap_or(registry::DEFAULT_REGISTRY);
    registry::registry_url(url).map_err(CliError::Registry)?;
    let store = Store { url, user };

    match command {
        "login" => {
            let secret = read_secret().map_err(CliError::Registry)?;
            store
                .call("store", Some(&secret))
                .map_err(CliError::Registry)?;
            println!("Stored credentials for {user} at {url} (not verified)");
        }
        "logout" => {
            store.call("clear", None).map_err(CliError::Registry)?;
            println!("Cleared unlocked credentials for {user} at {url}");
        }
        _ => {
            let project = project::find_project(&env::current_dir().map_err(CliError::Registry)?)
                .map_err(CliError::Project)?;
            let package = distribution::prepare(&project.root).map_err(CliError::Registry)?;
            let password = if stdin {
                read_secret()
            } else {
                store.call("lookup", None).and_then(secret)
            }
            .map_err(CliError::Registry)?;

            ZotClient::new(url)
                .and_then(|client| client.publish(user.to_owned(), password, selected, package))
                .map_err(CliError::Registry)?;
            println!("Published to {url}");
        }
    }

    Ok(())
}

fn read_secret() -> io::Result<String> {
    if io::stdin().is_terminal() {
        return Err(io::Error::other(
            "pipe the password to stdin to avoid terminal echo",
        ));
    }

    let mut bytes = Vec::new();
    io::stdin().take(4099).read_to_end(&mut bytes)?;
    secret(bytes)
}

fn secret(mut bytes: Vec<u8>) -> io::Result<String> {
    if bytes.last() == Some(&b'\n') {
        bytes.pop();

        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }

    String::from_utf8(bytes)
        .ok()
        .filter(|value| {
            !value.is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control)
        })
        .ok_or_else(|| io::Error::other("expected one nonempty password line up to 4096 bytes"))
}

struct Store<'a> {
    url: &'a str,
    user: &'a str,
}

impl Store<'_> {
    fn call(&self, action: &str, input: Option<&str>) -> io::Result<Vec<u8>> {
        let mut command = Command::new("/usr/bin/secret-tool");
        command.arg(action);

        if input.is_some() {
            command.arg("--label=depbolt registry");
        }

        let mut child = command
            .args([
                "application",
                "depbolt",
                "registry",
                self.url,
                "user",
                self.user,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| {
                io::Error::other("cannot start /usr/bin/secret-tool for Linux Secret Service")
            })?;
        let write = if let Some(value) = input {
            child
                .stdin
                .take()
                .expect("piped stdin")
                .write_all(value.as_bytes())
        } else {
            Ok(())
        };

        let result = child.wait_with_output()?;
        write?;

        if !result.status.success() {
            return Err(io::Error::other(format!(
                "Secret Service {action} failed. Check the keyring and account."
            )));
        }

        Ok(result.stdout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_are_one_line_and_preserve_spaces() {
        assert_eq!(secret(b" a b \r\n".to_vec()).unwrap(), " a b ");

        for value in [
            vec![],
            vec![0xff],
            b"a\nb".to_vec(),
            vec![b'a'; 4097],
            b"\n".to_vec(),
        ] {
            assert!(secret(value).is_err());
        }
    }
}

//! `tapo-stream`: writes the live view of a Tapo camera as MPEG-TS.

use std::fs::File;
use std::io::{self, IsTerminal, Write};
use std::net::{SocketAddr, ToSocketAddrs};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use tapo_stream::{AccountSecret, Login, Resolution, STREAM_PORT, Session, discovery};

const USAGE: &str = "\
usage: tapo-stream [<address>] [options]

Without an address, the camera is looked for on the local network.
Without --password, the TP-Link account password is read from standard input.

  --password <s>          TP-Link account password
  --username <s>          send this username and the password as they are
  --resolution <HD|VGA>   default HD
  --channel <n>           default 0
  --out <path>            output file, or - for standard output (default poulailler.ts)
  --seconds <n>           stop after n seconds
  --find                  only list the cameras of the local network";

type Failure = Box<dyn std::error::Error>;

struct Options {
    address: Option<String>,
    username: Option<String>,
    password: Option<String>,
    resolution: Resolution,
    channel: u8,
    output: String,
    duration: Option<Duration>,
    only_find: bool,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Failure> {
    let Some(options) = parse(std::env::args().skip(1))? else {
        println!("{USAGE}");
        return Ok(());
    };
    if options.only_find {
        for camera in discovery::find_cameras()? {
            println!("{camera}");
        }
        return Ok(());
    }
    let address = match &options.address {
        Some(address) => resolve(address)?,
        None => *discovery::find_cameras()?
            .first()
            .ok_or("no camera awake on the local network")?,
    };
    let password = match options.password {
        Some(password) => password,
        None => read_password()?,
    };
    let login = match options.username {
        Some(username) => Login::Raw { username, password },
        None => Login::Account(AccountSecret::from_password(&password)),
    };
    let mut session = Session::open(address, &login, options.resolution, options.channel)?;
    eprintln!("streaming from {address} to {}", options.output);
    let mut output: Box<dyn Write> = match options.output.as_str() {
        "-" => Box::new(io::stdout()),
        path => Box::new(File::create(path)?),
    };
    let start = Instant::now();
    while options
        .duration
        .is_none_or(|duration| start.elapsed() < duration)
    {
        output.write_all(&session.next_media()?)?;
    }
    output.flush()?;
    Ok(())
}

fn parse(mut arguments: impl Iterator<Item = String>) -> Result<Option<Options>, Failure> {
    let mut options = Options {
        address: None,
        username: None,
        password: None,
        resolution: Resolution::High,
        channel: 0,
        output: "poulailler.ts".to_owned(),
        duration: None,
        only_find: false,
    };
    while let Some(argument) = arguments.next() {
        let mut value = || {
            arguments
                .next()
                .ok_or_else(|| format!("{argument} needs a value"))
        };
        match argument.as_str() {
            "-h" | "--help" => return Ok(None),
            "--find" => options.only_find = true,
            "--username" => options.username = Some(value()?),
            "--password" => options.password = Some(value()?),
            "--channel" => options.channel = value()?.parse()?,
            "--out" => options.output = value()?,
            "--seconds" => options.duration = Some(Duration::from_secs(value()?.parse()?)),
            "--resolution" => {
                options.resolution = match value()?.as_str() {
                    "HD" => Resolution::High,
                    "VGA" => Resolution::Low,
                    other => return Err(format!("unknown resolution: {other}").into()),
                }
            }
            address if !address.starts_with('-') && options.address.is_none() => {
                options.address = Some(address.to_owned());
            }
            other => return Err(format!("unknown argument: {other}\n\n{USAGE}").into()),
        }
    }
    Ok(Some(options))
}

fn resolve(address: &str) -> Result<SocketAddr, Failure> {
    let mut candidates = if address.contains(':') {
        address.to_socket_addrs()?
    } else {
        (address, STREAM_PORT).to_socket_addrs()?
    };
    Ok(candidates.next().ok_or("unknown address")?)
}

fn read_password() -> io::Result<String> {
    if io::stdin().is_terminal() {
        eprint!("TP-Link account password (visible as you type): ");
    }
    let mut password = String::new();
    io::stdin().read_line(&mut password)?;
    Ok(password.trim_end_matches(['\r', '\n']).to_owned())
}

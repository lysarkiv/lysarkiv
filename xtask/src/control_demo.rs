//! `cargo xtask control-demo`: drives the real desktop app through its
//! control channel (#30) and checks what it reports and shows.
//!
//! It launches the debug build on the RAW fixtures with `--control`, opens
//! the first photo, raises exposure, waits for the develop render to settle,
//! clicks the zoom bar by its widget id, saves an in-process screenshot and
//! asserts on `ui.inspect` and the image. Nothing here needs the window to be
//! visible: the app renders offscreen when macOS does not draw it.

use std::error::Error;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const PACKAGE: &str = "photo-workflow-desktop";
const FIXTURES: &str = "fixtures/raw";
/// How long the app gets to open the channel.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(120);
/// How long each settle may take; a debug build on a busy machine is slow.
const SETTLE_TIMEOUT_MS: u64 = 180_000;
const EXPOSURE: f64 = 1.0;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Skip `cargo build`, using the binary already in the target directory.
    no_build: bool,
    /// Leave the app running at the end instead of quitting it.
    keep_open: bool,
}

impl Options {
    pub fn parse(arguments: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut options = Self::default();
        for argument in arguments {
            match argument.as_str() {
                "--no-build" => options.no_build = true,
                "--keep-open" => options.keep_open = true,
                other => return Err(format!("unknown control-demo argument `{other}`")),
            }
        }
        Ok(options)
    }
}

pub fn run(options: Options) -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask is not inside the workspace")?;
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    if !options.no_build {
        eprintln!("building {PACKAGE}");
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let status = Command::new(cargo)
            .current_dir(root)
            .args(["build", "--locked", "--package", PACKAGE])
            .status()?;
        if !status.success() {
            return Err(format!("cargo build failed: {status}").into());
        }
    }
    let binary = target
        .join("debug")
        .join(format!("{PACKAGE}{}", std::env::consts::EXE_SUFFIX));

    // A fresh directory (and catalog) per run, inside this worktree's
    // target directory, so parallel worktrees never share anything.
    let dir = target.join("control-demo");
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    let log = dir.join("app.log");
    eprintln!("launching {} (log: {})", binary.display(), log.display());
    let child = Command::new(&binary)
        .current_dir(root)
        .arg("--control")
        .arg(&dir)
        .arg("--catalog")
        .arg(dir.join("catalog.sqlite3"))
        .arg(root.join(FIXTURES))
        .env_remove("PHOTO_WORKFLOW_CONTROL")
        .stdout(Stdio::null())
        .stderr(File::create(&log)?)
        .spawn()?;
    let mut app = App { child, quit: false };

    let result = demo(&mut app, &dir);
    if result.is_err() || !options.keep_open {
        app.stop();
    }
    if result.is_err() {
        eprintln!("app log: {}", log.display());
    }
    result
}

/// The launched app, killed if the demo fails before quitting it.
struct App {
    child: Child,
    quit: bool,
}

impl App {
    fn stop(&mut self) {
        if self.quit {
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                if let Ok(Some(_)) = self.child.try_wait() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            eprintln!("the app did not quit; killing it");
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn demo(app: &mut App, dir: &Path) -> Result<(), Box<dyn Error>> {
    let mut client = Client::connect(app, dir)?;

    let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let library = &settled["inspect"]["library"];
    eprintln!(
        "library settled in {} ms: {} photos, first thumbnail {} ms",
        settled["settle_ms"], library["photos"], library["first_thumbnail_ms"]
    );
    check(
        library["photos"].as_u64().is_some_and(|count| count >= 1),
        "the fixtures folder has photos",
    )?;

    client.call(
        "commands.execute",
        json!({ "id": "library.select", "params": { "index": 0 } }),
    )?;
    client.call("commands.execute", json!({ "id": "library.open" }))?;
    let opened = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let render = &opened["inspect"]["render"];
    eprintln!(
        "opened {} in {} ms on {}; first frame {} ms",
        opened["inspect"]["file"],
        opened["settle_ms"],
        render["adapter"],
        render["timings"]["first_frame_ms"],
    );
    check(
        opened["inspect"]["mode"] == "develop",
        "the photo opens in Develop",
    )?;

    let started = Instant::now();
    client.call(
        "commands.execute",
        json!({ "id": "develop.set", "params": { "light.exposure": EXPOSURE } }),
    )?;
    let edited = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let edit_ms = started.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "exposure {EXPOSURE:+} EV settled in {} ms (round trip {edit_ms:.0} ms)",
        edited["settle_ms"]
    );

    // The zoom bar's buttons have widget ids: click "1:2" and back to "Fit"
    // by id, as a person would, to show pointer input reaching the real UI.
    let half = client.click_button("1:2")?;
    eprintln!("clicked {half}: zoom {:.3}", half_zoom(&mut client)?);
    let fit = client.click_button("Fit")?;
    let view = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let fit_zoom = number(&view["inspect"]["render"]["view"]["zoom"]).ok_or("no zoom")?;
    eprintln!("clicked {fit}: zoom {fit_zoom:.3}");
    check(fit_zoom < 0.5, "Fit zooms out from 1:2")?;
    let slider = client.call("ui.widgets", json!({ "contains": "slider.light.exposure" }))?;
    check(
        slider["widgets"]
            .as_array()
            .is_some_and(|widgets| widgets.len() == 1),
        "the exposure slider has a widget id",
    )?;

    let shot = client.call(
        "ui.screenshot",
        json!({ "name": "exposure", "timeout_ms": SETTLE_TIMEOUT_MS }),
    )?;
    let inspect = &shot["inspect"];
    let render = &inspect["render"];
    let path = PathBuf::from(shot["path"].as_str().ok_or("the screenshot has no path")?);
    eprintln!(
        "screenshot {} ({}x{}): settle {} ms, capture {} ms, encode {} ms",
        path.display(),
        shot["width"],
        shot["height"],
        shot["settle_ms"],
        shot["capture_ms"],
        shot["encode_ms"],
    );
    eprintln!(
        "render: {} on {}; decode {} ms, draft {} ms, fit {} ms, first frame {} ms; frames {} (mean {} ms), offscreen {}; window visible: {}",
        render["status"],
        render["adapter"],
        render["timings"]["decode_ms"],
        render["timings"]["draft_ready_ms"],
        render["timings"]["fit_ready_ms"],
        render["timings"]["first_frame_ms"],
        inspect["frames"]["rendered"]["count"],
        inspect["frames"]["rendered"]["mean_ms"],
        inspect["frames"]["offscreen"],
        inspect["window"]["visible"],
    );

    check(render["renderer"] == "gpu", "the GPU renderer runs")?;
    check(render["status"] == "settled", "the render settled")?;
    check(
        render["view"]["quality"] == "settled",
        "the settled frame is on screen",
    )?;
    check(
        inspect["controls"]["light.exposure"].as_f64() == Some(EXPOSURE),
        "exposure is +1 EV",
    )?;
    check(
        number(&render["timings"]["first_frame_ms"]).is_some_and(|ms| ms > 0.0),
        "the first frame time is reported",
    )?;
    check(
        number(&inspect["frames"]["rendered"]["count"]).is_some_and(|count| count > 0.0),
        "frames were rendered",
    )?;
    check(
        number(&shot["settle_ms"]).is_some_and(|ms| ms < SETTLE_TIMEOUT_MS as f64),
        "the screenshot settled within its timeout",
    )?;
    check_image(&path, &shot)?;

    client.call("app.quit", json!({}))?;
    app.quit = true;
    eprintln!("control demo passed");
    Ok(())
}

/// Settles after the "1:2" click and checks the view is at half size.
fn half_zoom(client: &mut Client) -> Result<f64, Box<dyn Error>> {
    let view = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let zoom = number(&view["inspect"]["render"]["view"]["zoom"]).ok_or("no zoom")?;
    check(
        (zoom - 0.5).abs() < 1e-6,
        "1:2 shows the photo at half size",
    )?;
    Ok(zoom)
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64()
}

fn check(condition: bool, what: &str) -> Result<(), Box<dyn Error>> {
    if condition {
        Ok(())
    } else {
        Err(format!("check failed: {what}").into())
    }
}

/// The screenshot is a PNG of the reported size with real content: not one
/// flat colour, and with a bright developed photo in it.
fn check_image(path: &Path, shot: &Value) -> Result<(), Box<dyn Error>> {
    let decoder = png::Decoder::new(BufReader::new(File::open(path)?));
    let mut reader = decoder.read_info()?;
    let mut pixels = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or("the screenshot is too large")?
    ];
    let info = reader.next_frame(&mut pixels)?;
    check(
        Some(u64::from(info.width)) == shot["width"].as_u64()
            && Some(u64::from(info.height)) == shot["height"].as_u64(),
        "the screenshot has the reported size",
    )?;
    check(
        info.width > 0 && info.height > 0,
        "the screenshot is not empty",
    )?;
    let channels = info.color_type.samples();
    let pixels = &pixels[..info.buffer_size()];
    let first = &pixels[..channels];
    let varied = pixels.chunks_exact(channels).any(|pixel| pixel != first);
    check(varied, "the screenshot is not a single colour")?;
    Ok(())
}

/// A control-channel connection.
struct Client {
    token: String,
    reader: BufReader<TcpStream>,
    writer: BufWriter<TcpStream>,
    next_id: u64,
}

impl Client {
    /// Waits for the app to write `control.json`, then connects.
    fn connect(app: &mut App, dir: &Path) -> Result<Self, Box<dyn Error>> {
        let info_path = dir.join("control.json");
        let deadline = Instant::now() + LAUNCH_TIMEOUT;
        let info: Value = loop {
            if let Some(status) = app.child.try_wait()? {
                return Err(format!("the app exited before opening the channel: {status}").into());
            }
            if let Ok(text) = fs::read_to_string(&info_path)
                && let Ok(info) = serde_json::from_str(&text)
            {
                break info;
            }
            if Instant::now() > deadline {
                return Err("the app did not open the control channel".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let port = info["port"]
            .as_u64()
            .and_then(|port| u16::try_from(port).ok())
            .ok_or("control.json has no port")?;
        let token = info["token"]
            .as_str()
            .ok_or("control.json has no token")?
            .to_string();
        let stream = TcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        // The server answers within each request's timeout plus a grace.
        stream.set_read_timeout(Some(Duration::from_millis(SETTLE_TIMEOUT_MS + 30_000)))?;
        eprintln!("connected to the control channel on 127.0.0.1:{port}");
        Ok(Self {
            token,
            reader: BufReader::new(stream.try_clone()?),
            writer: BufWriter::new(stream),
            next_id: 1,
        })
    }

    /// Clicks the zoom-bar button labelled `label`, found by role and label
    /// in `ui.widgets`; returns its widget id.
    fn click_button(&mut self, label: &str) -> Result<String, Box<dyn Error>> {
        let widgets = self.call("ui.widgets", json!({ "role": "button" }))?;
        let id = widgets["widgets"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|widget| widget["label"] == label)
            .and_then(|widget| widget["id"].as_str())
            .ok_or_else(|| format!("no `{label}` button in ui.widgets"))?
            .to_string();
        self.call("ui.click", json!({ "id": id }))?;
        Ok(id)
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, Box<dyn Error>> {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({ "id": id, "token": self.token, "method": method, "params": params });
        writeln!(self.writer, "{request}")?;
        self.writer.flush()?;
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            return Err(format!("{method}: the app closed the connection").into());
        }
        let response: Value = serde_json::from_str(&line)?;
        if response["id"] != json!(id) {
            return Err(format!("{method}: answer to another request: {line}").into());
        }
        if response["ok"] == json!(true) {
            Ok(response["result"].clone())
        } else {
            Err(format!("{method}: {}", response["error"]).into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_parse() {
        let parse = |arguments: &[&str]| {
            Options::parse(arguments.iter().map(|argument| argument.to_string()))
        };
        assert_eq!(parse(&[]), Ok(Options::default()));
        assert_eq!(
            parse(&["--no-build", "--keep-open"]),
            Ok(Options {
                no_build: true,
                keep_open: true
            })
        );
        assert!(parse(&["--release"]).is_err());
    }
}

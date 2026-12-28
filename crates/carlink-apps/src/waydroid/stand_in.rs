//! `waydroid` and the root helper of the tests, without a process: starting a program
//! takes as long as a busy computer likes, and then a test would measure the computer.
//! Each call takes [`CALL`] of the test's own clock instead. That real programs are run
//! as they should is tested with real ones in `waydroid.rs` and `process.rs`.
//!
//! All they know is in files of one folder, see [`super::tests::Fakes`].

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::process::CmdOutput;

/// The names of the two programs. They are never there as files.
pub(super) const WAYDROID: &str = "stand-in-waydroid";
pub(super) const HELPER: &str = "stand-in-helper";

/// How long a call takes. Others get their turn meanwhile, as with a process.
const CALL: Duration = Duration::from_millis(20);

struct Folder<'a>(&'a Path);

impl Folder<'_> {
    fn has(&self, name: &str) -> bool {
        self.0.join(name).exists()
    }

    /// What is in this file; nothing without one.
    fn text(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap_or_default()
    }

    fn put(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }

    fn note(&self, args: &[&str]) {
        let calls = self.0.join("calls");
        let mut options = std::fs::OpenOptions::new();
        let mut file = options.create(true).append(true).open(calls).unwrap();
        writeln!(file, "{}", args.join(" ")).unwrap();
    }

    fn waydroid(&self, args: &[&str]) -> CmdOutput {
        match args {
            ["session", "start"] => {
                let _ = std::fs::remove_file(self.0.join("down"));
                good("")
            }
            ["session", "stop"] => {
                self.put("down", "x");
                good("")
            }
            ["prop", "set", name, value] => {
                self.put(name, &format!("{value}\n"));
                good("")
            }
            ["prop", "get", name] => good(self.text(name)),
            ["app", "list"] => good(format!("packageName: com.waze\n{}", self.text("apps"))),
            ["status"] if self.has("broken") => refused(""),
            ["status"] if !self.has("down") => good("Session: RUNNING\nContainer: RUNNING\n"),
            _ => good(""),
        }
    }

    fn helper(&self, args: &[&str]) -> CmdOutput {
        let what = args.first().copied().unwrap_or_default();
        let too_new = matches!(what, "drawn" | "private-apps") || args.get(1) == Some(&"wait");
        if self.has("refuse") {
            return refused("");
        }
        if self.has("old") && too_new {
            return refused("usage:\n");
        }
        match what {
            "quiet-bar" if self.has("loud") => refused(""),
            "android-stop" if self.has("undead") => refused(""),
            "heal-files" | "look-files" if self.has("blind") => refused(""),
            "keep-files" if self.has("blind") => refused("usage:\n"),
            "heal-files" | "look-files" | "keep-files" => good(self.text("files")),
            "android-state" => good(self.text("state")),
            "area" if !self.has("window") => good("session=1920x882\n"),
            "area" => good(self.text("window")),
            "density" => good(self.text("density")),
            "redraw" => good(self.text("redraws")),
            "open" if self.has("cold") => good("opened\ncold=1\n"),
            "open" => good("opened\n"),
            "drawn" if !self.has("picture") => good("drawn\n"),
            "drawn" => good(self.text("picture")),
            "pace" if self.has("group") => good("set\n"),
            "fire" => good(self.text("answer")),
            _ => good(""),
        }
    }
}

fn good(stdout: impl Into<String>) -> CmdOutput {
    CmdOutput {
        success: true,
        stdout: stdout.into(),
        stderr: String::new(),
    }
}

fn refused(stderr: &str) -> CmdOutput {
    CmdOutput {
        success: false,
        stdout: String::new(),
        stderr: stderr.into(),
    }
}

fn answer(program: &str, args: &[&str]) -> Option<CmdOutput> {
    let program = Path::new(program);
    let folder = Folder(program.parent()?);
    let name = program.file_name()?;
    let answer = if name == WAYDROID {
        folder.note(args);
        folder.waydroid(args)
    } else if name == HELPER {
        folder.note(args);
        folder.helper(args)
    } else {
        return None;
    };
    Some(answer)
}

/// The answer of a stand-in; `None` when `program` is a real one.
pub(crate) async fn run(program: &str, args: &[&str]) -> Option<CmdOutput> {
    let answer = answer(program, args)?;
    tokio::time::sleep(CALL).await;
    Some(answer)
}

/// The process that a stand-in would leave running.
#[derive(Debug)]
pub struct Left {
    folder: PathBuf,
    over: bool,
}

/// The same for a program that is left running.
pub(crate) fn leave(program: &str, args: &[&str]) -> Option<Left> {
    answer(program, args)?;
    let folder = Path::new(program).parent()?.to_owned();
    // Only the one of a session of our own stays.
    let over = args != ["session", "start"] || Folder(&folder).has("foreign");
    Some(Left { folder, over })
}

impl Left {
    /// It ends with Android, unless it is `deaf`, and does not come back.
    pub(crate) fn is_over(&mut self) -> bool {
        let folder = Folder(&self.folder);
        self.over = self.over || (folder.has("down") && !folder.has("deaf"));
        self.over
    }

    pub(crate) fn kill(&mut self) {
        self.over = true;
    }
}

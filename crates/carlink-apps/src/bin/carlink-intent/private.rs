//! The apps that show the owner's Google account: switched off inside Android, and
//! switched on again. The list is [`ACCOUNT_APPS`], never an argument.

use anyhow::{Context, Result};
use carlink_core::google::ACCOUNT_APPS;

use super::{one_call, reply_detail, shell};

/// Our own note in Android's settings: the apps that we have switched off, with colons
/// between them. Only these are switched on again; one that the owner switched off himself
/// stays as he left it.
const MARK: &str = "carlink_private_apps";

/// `pm disable-user` is what "Disable" in Android's settings does. The app ends at once and
/// keeps its data. Android remembers it over its starts, but Google Play offers "Enable", so
/// it is told again whenever one of them is seen.
fn script(on: bool) -> String {
    // While Android starts, the list is empty or not whole.
    let start = format!(
        "pm list packages -e --user 0 | grep -Fqx package:android || exit 0\n\
         note=$(settings get global {MARK})\n"
    );
    if on {
        let names = ACCOUNT_APPS.map(|p| p.replace('.', "\\.")).join("|");
        // The note comes first: after a power cut between the two nothing is forgotten.
        return format!(
            "{start}case \"$note\" in '') exit 0;; null) note=;; esac\n\
             open() {{ pm list packages -e --user 0 | grep -xE 'package:({names})' | cut -d: -f2; }}\n\
             apps=$(open)\n\
             if [ -n \"$apps\" ]; then\n\
             for p in $apps; do\n\
             case \":$note:\" in *\":$p:\"*) ;; *) note=${{note:+$note:}}$p;; esac\n\
             done\n\
             settings put global {MARK} \"$note\"\n\
             [ \"$(settings get global {MARK})\" = \"$note\" ] || exit 0\n\
             for p in $apps; do pm disable-user --user 0 $p >/dev/null; done\n\
             [ -z \"$(open)\" ] || exit 0\n\
             fi\n\
             echo private=on\nexit\n"
        );
    }
    let names = ACCOUNT_APPS.join(" ");
    format!(
        "{start}case \"$note\" in '') exit 0;; null) echo private=own; exit 0;; esac\n\
         shut() {{ pm list packages -d --user 0 | grep -Fqx \"package:$1\"; }}\n\
         ok=1\n\
         for p in {names}; do\n\
         case \":$note:\" in *\":$p:\"*) ;; *) continue;; esac\n\
         shut $p || continue\n\
         pm enable --user 0 $p >/dev/null\n\
         if shut $p; then ok=; fi\n\
         done\n\
         [ -n \"$ok\" ] || exit 0\n\
         settings delete global {MARK} >/dev/null\n\
         echo private=off\nexit\n"
    )
}

/// Switches these apps off, or those that we have switched off on again.
pub fn apps(on: bool) -> Result<String> {
    let out = shell(&script(on), one_call())?;
    answer(&out.stdout, on).map(str::to_owned).with_context(|| {
        format!(
            "Android kept the apps of the Google account as they were: {}",
            reply_detail(&out.stdout, &out.stderr)
        )
    })
}

fn answer(stdout: &str, on: bool) -> Option<&'static str> {
    let known: &[&str] = if on {
        &["private=on\n"]
    } else {
        &["private=off\n", "private=own\n"]
    };
    let said = |word: &str| stdout.lines().any(|l| l.trim() == word.trim_end());
    known.iter().copied().find(|word| said(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    const GMAIL: &str = "com.google.android.gm";
    #[cfg(unix)]
    const DRIVE: &str = "com.google.android.apps.docs";
    #[cfg(unix)]
    const CHROME: &str = "com.android.chrome";

    #[test]
    fn android_has_to_say_that_it_did_it() {
        assert_eq!(answer("private=on\n", true), Some("private=on\n"));
        assert_eq!(answer("private=own\n", false), Some("private=own\n"));
        for (text, on) in [
            ("private=on\n", false),
            ("", true),
            ("private=on; id\n", true),
        ] {
            assert_eq!(answer(text, on), None, "{text}");
        }
        // Names of packages and nothing else get into a script that runs as root.
        assert!(ACCOUNT_APPS.iter().all(|p| super::super::valid_package(p)));
        for word in ["uninstall", "clear", "com.google.android.gms", "vending"] {
            assert!(!script(true).contains(word) && !script(false).contains(word));
        }
    }

    /// An Android whose apps are files with `on` or `off` in them. It still starts with the
    /// file `down`, and changes no app with `deaf`.
    #[cfg(unix)]
    struct FakeAndroid(tempfile::TempDir);

    #[cfg(unix)]
    impl FakeAndroid {
        fn new(apps: &[(&str, &str)]) -> Self {
            let a = Self(tempfile::tempdir().unwrap());
            std::fs::create_dir(a.0.path().join("apps")).unwrap();
            for (name, state) in apps {
                a.set(name, state);
            }
            a.set("android", "on");
            a.set("com.google.android.gms", "on");
            a
        }

        fn set(&self, app: &str, state: &str) {
            std::fs::write(self.0.path().join("apps").join(app), format!("{state}\n")).unwrap();
        }

        fn is_on(&self, app: &str) -> bool {
            let state = std::fs::read_to_string(self.0.path().join("apps").join(app));
            state.unwrap().trim() == "on"
        }

        fn flag(&self, name: &str, up: bool) {
            let file = self.0.path().join(name);
            if up {
                std::fs::write(file, "").unwrap();
            } else {
                std::fs::remove_file(file).unwrap();
            }
        }

        fn note(&self) -> Option<String> {
            let text = std::fs::read_to_string(self.0.path().join(MARK)).ok()?;
            Some(text.trim().to_owned())
        }

        fn tell(&self, on: bool) -> Option<&'static str> {
            let fakes = format!(
                "cd '{}' || exit 1\n\
                 pm() {{ [ ! -e down ] || return 1\n\
                 case \"$1 $2 $3\" in\n\
                 'list packages -e') grep -lx on apps/* | sed 's,apps/,package:,';;\n\
                 'list packages -d') grep -lx off apps/* | sed 's,apps/,package:,';;\n\
                 'disable-user --user 0') [ -e deaf ] || echo off >\"apps/$4\";;\n\
                 'enable --user 0') [ -e deaf ] || echo on >\"apps/$4\";;\n\
                 *) echo \"$*\" >>other;;\n\
                 esac; }}\n\
                 settings() {{ case $1 in\n\
                 get) if [ -e \"$3\" ]; then cat \"$3\"; else echo null; fi;;\n\
                 put) echo \"$4\" >\"$3\";;\n\
                 delete) rm -f \"$3\"; echo 'Deleted 1 rows';;\n\
                 esac; }}\n",
                self.0.path().display()
            );
            let script = fakes + &script(on);
            let shell = std::process::Command::new("/bin/sh");
            let out = super::super::run_script(shell, &script, one_call()).unwrap();
            assert!(!self.0.path().join("other").exists(), "another command");
            answer(&out.stdout, on)
        }
    }

    #[cfg(unix)]
    #[test]
    fn mail_and_files_are_switched_off_and_nothing_else() {
        let zoo = "org.example.zoo";
        // The name begins like the one of Gmail, and a dot is a dot.
        let (longer, other) = ("com.google.android.gmx", "comxgoogle.android.gm");
        let a = FakeAndroid::new(&[
            (GMAIL, "on"),
            (DRIVE, "on"),
            (zoo, "on"),
            (longer, "on"),
            (other, "on"),
        ]);
        assert_eq!(a.tell(true), Some("private=on\n"));
        assert!(!a.is_on(GMAIL) && !a.is_on(DRIVE));
        for app in [zoo, longer, other, "android", "com.google.android.gms"] {
            assert!(a.is_on(app), "{app}");
        }
        // Somebody taps "Enable" in Google Play, and installs one more.
        a.set(GMAIL, "on");
        a.set(CHROME, "on");
        assert_eq!(a.tell(true), Some("private=on\n"));
        assert!(!a.is_on(GMAIL) && !a.is_on(CHROME));
        assert_eq!(a.note().unwrap().split(':').count(), 3);
        assert_eq!(a.tell(false), Some("private=off\n"));
        assert!(a.is_on(GMAIL) && a.is_on(DRIVE) && a.is_on(CHROME));
        assert_eq!(a.note(), None);
        assert_eq!(a.tell(false), Some("private=own\n"));
    }

    #[cfg(unix)]
    #[test]
    fn what_the_owner_switched_off_himself_stays_off() {
        let a = FakeAndroid::new(&[(GMAIL, "on"), (DRIVE, "off")]);
        assert_eq!(a.tell(true), Some("private=on\n"));
        assert_eq!(a.note().as_deref(), Some(GMAIL));
        assert_eq!(a.tell(false), Some("private=off\n"));
        assert!(a.is_on(GMAIL) && !a.is_on(DRIVE));
    }

    #[cfg(unix)]
    #[test]
    fn an_android_that_starts_or_refuses_is_asked_again() {
        let a = FakeAndroid::new(&[(GMAIL, "on")]);
        a.flag("down", true);
        assert_eq!(a.tell(true), None);
        assert_eq!(a.note(), None);
        a.flag("down", false);
        a.flag("deaf", true);
        assert_eq!(a.tell(true), None);
        a.flag("deaf", false);
        // It is ours already, although it did not go off the first time.
        assert_eq!(a.note().as_deref(), Some(GMAIL));
        assert_eq!(a.tell(true), Some("private=on\n"));
        a.flag("deaf", true);
        assert_eq!(a.tell(false), None);
        a.flag("deaf", false);
        assert_eq!(a.tell(false), Some("private=off\n"));
        assert!(a.is_on(GMAIL));
    }

    /// The note can be written by others too. Only names from the list are used from it.
    #[cfg(unix)]
    #[test]
    fn a_strange_note_does_nothing() {
        let a = FakeAndroid::new(&[(GMAIL, "off"), ("org.example.zoo", "off")]);
        let note = format!("$(touch other):org.example.zoo:{GMAIL}");
        std::fs::write(a.0.path().join(MARK), note).unwrap();
        assert_eq!(a.tell(false), Some("private=off\n"));
        assert!(a.is_on(GMAIL) && !a.is_on("org.example.zoo"));
    }
}

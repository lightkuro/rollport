//! Rollport from a terminal: `rollport import` does what the Import button
//! does and ends, for a script or a scheduled task.
//!
//! It is the same app with its window never shown. The watcher, the walk and
//! the copy are the ones the window uses, and they answer to the same state;
//! this only reads that state, says in words what the window would show, and
//! starts the import once there is one to start. So a folder is imported
//! into the same way whichever of the two did it.
//!
//! It changes nothing the window remembers: `--to` is for this run.

use std::{
    ffi::OsString,
    io::Write,
    path::PathBuf,
    time::{Duration, Instant},
};

use tauri::AppHandle;

use crate::{
    choose_folder, note, peek,
    state::{Device, End, Flow, FolderView, Need, Report, RollView, Run, Source, State},
};

/// What the words on the command line ask for.
#[derive(Debug, PartialEq)]
pub enum Asked {
    /// The window, as a double click does.
    Window,
    /// An import without the window.
    Import(Options),
    /// Something to say, and the code to end with.
    Say { text: String, code: i32 },
}

#[derive(Debug, PartialEq)]
pub struct Options {
    /// The folder to import into, for this run. None: the folder the iPhone
    /// last imported into.
    pub to: Option<PathBuf>,
    /// How long to wait for an iPhone that can be read.
    pub wait: Duration,
}

/// An iPhone plugged in a moment ago takes a few seconds to answer.
const SHORTEST_WAIT: Duration = Duration::from_secs(5);
const USUAL_WAIT: Duration = Duration::from_secs(60);

/// Ended, having done all there was to do.
pub const DONE: i32 = 0;
/// An import ran, and not everything new was imported.
pub const PARTLY: i32 = 1;
/// No import could start.
pub const NOT_STARTED: i32 = 2;

fn usage() -> String {
    format!(
        "Rollport {version}: copies new photos and videos from an iPhone to a folder.

  rollport                   open the window
  rollport import            import what is new, without the window
      --to <folder>          the folder to import into, for this run; without
                             it, the folder this iPhone last imported into
      --wait <seconds>       how long to wait for an iPhone that is plugged
                             in, unlocked and trusted ({wait} if not given)
  rollport --version
  rollport --help

An import goes by the folder's own settings: its file names, its media types
and what it does with hidden photos. It ends with 0 when everything new was
imported, 1 when something was not, and 2 when it could not start.
",
        version = env!("CARGO_PKG_VERSION"),
        wait = USUAL_WAIT.as_secs(),
    )
}

/// Read the command line, without the program's own name. Only a first word
/// that is one of ours asks for anything but the window: a system may start
/// an app with words of its own, and those must still open it.
pub fn asked(mut words: impl Iterator<Item = OsString>) -> Asked {
    let say = |text: String, code| Asked::Say { text, code };
    let refuse = |why: String| say(format!("{why}\n\n{}", usage()), NOT_STARTED);

    let Some(first) = words.next() else {
        return Asked::Window;
    };

    match first.to_str() {
        Some("help" | "--help" | "-h") => return say(usage(), DONE),
        Some("version" | "--version" | "-V") => {
            return say(format!("Rollport {}\n", env!("CARGO_PKG_VERSION")), DONE);
        }
        Some("import") => {}
        _ => return Asked::Window,
    }

    let mut options = Options {
        to: None,
        wait: USUAL_WAIT,
    };

    while let Some(word) = words.next() {
        match word.to_str() {
            Some("--help" | "-h") => return say(usage(), DONE),
            Some("--to") => match words.next() {
                Some(folder) if !folder.is_empty() => options.to = Some(PathBuf::from(folder)),
                _ => return refuse("--to needs a folder after it.".into()),
            },
            Some("--wait") => {
                let seconds = words
                    .next()
                    .and_then(|seconds| seconds.to_str()?.parse::<u64>().ok());
                match seconds {
                    Some(seconds) => options.wait = Duration::from_secs(seconds).max(SHORTEST_WAIT),
                    None => return refuse("--wait needs a number of seconds after it.".into()),
                }
            }
            _ => {
                return refuse(format!("import does not take {}.", word.to_string_lossy()));
            }
        }
    }

    Asked::Import(options)
}

/// Words for whoever started us, on the terminal or in the file its output
/// goes to. A terminal that has gone away is no reason to stop an import.
pub fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

/// On Windows the app is built without a console, so that a double click
/// opens no black window. Started from a terminal, it borrows that one for
/// its words. Where the output was sent to a file instead, it stays there.
pub fn console() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

        // SAFETY: takes no pointers. Failing means there is no terminal to
        // borrow, and the words go nowhere, as they would have.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
}

/// On Linux the app cannot start without a desktop to draw on, shown or
/// not: GTK refuses. Said in words rather than as GTK's panic.
pub fn startable() -> Result<(), String> {
    if cfg!(target_os = "linux")
        && std::env::var_os("DISPLAY").is_none()
        && std::env::var_os("WAYLAND_DISPLAY").is_none()
    {
        return Err(
            "Rollport needs a desktop session on Linux, also for an import without \
             its window: neither DISPLAY nor WAYLAND_DISPLAY is set. In a scheduled \
             task, set DISPLAY to the session's, or start it with xvfb-run."
                .into(),
        );
    }

    Ok(())
}

/// What there is to do now, read from the state as the window reads it.
#[derive(Debug, PartialEq)]
enum Step {
    /// Not yet. `idle` while it waits for a person: an iPhone to plug in,
    /// unlock or trust. The wait that `--wait` limits is made of those.
    Wait { line: String, idle: bool },
    /// Over before an import: nothing to do, or nothing that can be done.
    End { line: String, code: i32 },
    /// There are new photos, and everything an import needs.
    Go { line: String },
}

const NO_IPHONE: &str = "Waiting for an iPhone: plug it in with a USB cable and unlock it.";

fn step(flow: &Flow) -> Step {
    let wait = |line: &str, idle| Step::Wait {
        line: line.into(),
        idle,
    };
    let end = |line: String, code| Step::End { line, code };

    // The iPhone first: which folder is its own is only known once it is
    // here, and a folder asked for with --to is opened once it is.
    let name = match &flow.source {
        Source::Unavailable { reason } => {
            return wait(&format!("Cannot see iPhones: {reason}"), true);
        }
        Source::Missing | Source::Listed { chosen: None, .. } => return wait(NO_IPHONE, true),
        Source::Listed {
            chosen: Some(Device::Waiting { need, .. }),
            ..
        } => {
            return match need {
                Need::Trust => wait("Tap Trust on the iPhone, then enter its passcode.", true),
                Need::Unlock => wait("Unlock the iPhone.", true),
                Need::Replug => wait(
                    "Trust was refused. Unplug the iPhone and plug it in again, then tap Trust.",
                    true,
                ),
                Need::Failed { reason } => {
                    wait(&format!("Cannot connect to the iPhone: {reason}"), true)
                }
            };
        }
        Source::Listed {
            chosen: Some(Device::Ready { name, .. }),
            ..
        } => name,
    };

    let folder = match &flow.folder {
        FolderView::Unset { .. } => {
            return end(
                format!(
                    "{name} has no folder to import into yet. Say where with --to <folder>, \
                     or choose a folder in the window once."
                ),
                NOT_STARTED,
            );
        }
        FolderView::Opening { .. } => return wait("Opening the folder.", false),
        FolderView::Broken { path, reason } => {
            return end(
                format!("Cannot use the folder {path}: {reason}"),
                NOT_STARTED,
            );
        }
        FolderView::Known { path, .. } => path,
    };
    // As State::start_import refuses it.
    let hidden_apart = matches!(
        &flow.folder,
        FolderView::Known { takes, hidden_place, .. } if !takes.hidden() || hidden_place.apart()
    );

    match &flow.roll {
        None => wait("Reading the camera roll.", false),
        // A locked iPhone answers, but not with its files. Rollport keeps
        // asking, and so the wait for a person goes on.
        Some(RollView::Reading {
            failed: Some(Need::Unlock),
            ..
        }) => wait("Unlock the iPhone.", true),
        Some(RollView::Reading {
            failed: Some(need), ..
        }) => wait(&format!("Cannot read the camera roll yet: {need}"), true),
        Some(RollView::Reading { .. }) => wait("Reading the camera roll.", false),
        Some(RollView::Done {
            new,
            undated,
            missed,
            ..
        }) => {
            if new.files == 0 {
                // As the window: a reading that could not see everything
                // cannot say everything is here.
                if *undated || *missed > 0 {
                    return end(
                        format!(
                            "Nothing new was found, but Rollport could not read everything on \
                             {name}, so it cannot tell if {folder} has it all. Try again."
                        ),
                        PARTLY,
                    );
                }
                return end(
                    format!("Up to date: {folder} has every photo and video of {name}."),
                    DONE,
                );
            }

            if *undated && hidden_apart {
                return end(
                    "Rollport could not read which photos are hidden on this iPhone, and this \
                     folder keeps hidden photos apart or leaves them on the iPhone, so nothing \
                     is imported. Try again, or change Hidden album in the window's Options."
                        .into(),
                    NOT_STARTED,
                );
            }

            Step::Go {
                line: format!(
                    "Importing {} from {name} into {folder}: {}, {}.",
                    many(new.items, "photo or video", "photos and videos"),
                    many(new.files, "file", "files"),
                    size(new.bytes),
                ),
            }
        }
    }
}

fn many(n: usize, one: &str, more: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { more })
}

/// A size as the window says it, near enough: "4.1 GB".
fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut n = bytes as f64;
    let mut unit = 0;

    while n >= 999.5 && unit < UNITS.len() - 1 {
        n /= 1000.0;
        unit += 1;
    }

    if unit > 0 && n < 9.95 {
        format!("{n:.1} {}", UNITS[unit])
    } else {
        format!("{n:.0} {}", UNITS[unit])
    }
}

/// How far a running copy is, in a line.
fn progress(state: &State) -> Option<String> {
    let Some(Run::Copying { progress, .. }) = &state.run else {
        return None;
    };

    let percent = progress.bytes * 100 / progress.total_bytes.max(1);
    let left = match progress.eta {
        Some(seconds) if seconds >= 90 => format!(", about {} minutes left", (seconds + 30) / 60),
        Some(seconds) if seconds >= 45 => ", about a minute left".into(),
        Some(_) => ", less than a minute left".into(),
        None => String::new(),
    };

    Some(format!(
        "  {percent:>3}%  {} of {}{left}",
        progress.done, progress.total
    ))
}

/// How often the state is looked at, and how often a running copy says how
/// far it is.
const LOOK: Duration = Duration::from_millis(250);
const TELL: Duration = Duration::from_secs(10);

/// Import what is new, saying what happens, and answer the code to end with.
pub async fn import(app: AppHandle, options: Options) -> i32 {
    let to = match options.to.as_deref().map(std::path::absolute) {
        Some(Ok(folder)) if folder.is_dir() => Some(folder),
        Some(_) => {
            say("Cannot find the folder given with --to. It has to be there already.");
            return NOT_STARTED;
        }
        None => None,
    };

    note(&app, "command line: import");

    // Said once each: a wait is one line, however long it lasts.
    let mut said = String::new();
    let mut idle = Duration::ZERO;
    let mut looked = Instant::now();

    loop {
        // Taking an iPhone opens the folder it last imported into. Asked
        // for another, that one is opened in its place, as choosing it in
        // the window does: for this run, since nothing is remembered.
        let elsewhere = to.as_ref().filter(|to| {
            peek(&app, |state| {
                state.phone.is_some()
                    && !state.copying()
                    && state.folder.path() != Some(to.as_path())
            })
        });
        if let Some(to) = elsewhere {
            choose_folder(&app, to.clone());
        }

        let (flow, on_phone) = peek(&app, |state| (state.view(), state.phone.is_some()));

        // Until its folder is the one asked for, an iPhone's own folder is
        // not what this run is about.
        let now = if to.is_some() && !on_phone {
            match step(&flow) {
                wait @ Step::Wait { idle: true, .. } => wait,
                _ => Step::Wait {
                    line: NO_IPHONE.into(),
                    idle: true,
                },
            }
        } else {
            step(&flow)
        };

        match now {
            Step::Go { line } => {
                say(&line);
                break;
            }
            Step::End { line, code } => {
                say(&line);
                return code;
            }
            Step::Wait {
                line,
                idle: waiting,
            } => {
                if line != said {
                    say(&line);
                    said = line;
                }

                let since = looked.elapsed();
                looked = Instant::now();
                idle = if waiting {
                    idle + since
                } else {
                    Duration::ZERO
                };

                if idle >= options.wait {
                    say(&format!(
                        "No iPhone could be read in {} seconds. Nothing was imported.",
                        options.wait.as_secs()
                    ));
                    return NOT_STARTED;
                }
            }
        }

        tokio::time::sleep(LOOK).await;
    }

    // What the Import button does. It answers once the copy is over and
    // its report has landed.
    let copy = crate::import(&app);
    tokio::pin!(copy);
    let mut tell = tokio::time::interval(TELL);
    tell.tick().await;

    let report = loop {
        tokio::select! {
            report = &mut copy => break report,
            _ = tell.tick() => {
                if let Some(line) = peek(&app, progress) {
                    say(&line);
                }
            }
        }
    };

    // Refused between the look and the start: the iPhone left or was locked,
    // or another import took the last new file.
    let Some(report) = report else {
        say(
            "The import could not start: the iPhone was locked, or it or the folder changed. Try again.",
        );
        return NOT_STARTED;
    };

    say(report.details.trim_end());
    if matches!(report.end, End::Unplugged) {
        say("The iPhone was unplugged. Run it again to import the rest.");
    }

    ended(&report)
}

/// The code an import ends with: 0 only when everything new was imported.
fn ended(report: &Report) -> i32 {
    match (&report.end, &report.trouble) {
        (End::Done, None) => DONE,
        // Before a file moved: another import holds the folder, or it could
        // not be written to at all.
        (End::Busy, _) => NOT_STARTED,
        (End::Failed { .. }, _) if report.imported == 0 => NOT_STARTED,
        _ => PARTLY,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{
        Devices, Folder, FolderFacts, Media, Place, Setting, Settings, Takes, Walked, key,
    };
    use std::collections::{HashMap, HashSet};

    fn words(line: &str) -> impl Iterator<Item = OsString> {
        line.split_whitespace()
            .map(OsString::from)
            .collect::<Vec<_>>()
            .into_iter()
    }

    /// A double click, and whatever a system adds to one, opens the window.
    #[test]
    fn only_our_own_first_word_asks_for_anything_but_the_window() {
        assert_eq!(asked(words("")), Asked::Window);
        // What macOS used to pass an app it started, and a file dropped on
        // the icon.
        assert_eq!(asked(words("-psn_0_12345")), Asked::Window);
        assert_eq!(asked(words("/home/anna/Pictures")), Asked::Window);
        assert_eq!(asked(words("--to /tmp")), Asked::Window);
    }

    #[test]
    fn import_takes_a_folder_and_a_wait() {
        assert_eq!(
            asked(words("import")),
            Asked::Import(Options {
                to: None,
                wait: USUAL_WAIT
            })
        );
        assert_eq!(
            asked(words("import --to /mnt/photos --wait 300")),
            Asked::Import(Options {
                to: Some("/mnt/photos".into()),
                wait: Duration::from_secs(300)
            })
        );
        // An iPhone needs a moment to answer at all.
        assert_eq!(
            asked(words("import --wait 0")),
            Asked::Import(Options {
                to: None,
                wait: SHORTEST_WAIT
            })
        );
    }

    #[test]
    fn what_import_cannot_take_is_refused_with_the_usage() {
        for line in [
            "import --to",
            "import --wait",
            "import --wait soon",
            "import --delete",
            "import /mnt/photos",
        ] {
            match asked(words(line)) {
                Asked::Say { text, code } => {
                    assert_eq!(code, NOT_STARTED, "{line}");
                    assert!(text.contains("rollport import"), "{line}");
                }
                other => panic!("{line}: {other:?}"),
            }
        }
    }

    #[test]
    fn help_and_version_are_said_and_end_well() {
        for line in ["--help", "-h", "help", "import --help"] {
            assert!(
                matches!(asked(words(line)), Asked::Say { code: DONE, text } if text.contains("--to <folder>")),
                "{line}"
            );
        }
        assert!(matches!(
            asked(words("--version")),
            Asked::Say { code: DONE, text } if text.starts_with("Rollport ")
        ));
    }

    #[test]
    fn a_size_reads_as_the_window_says_it() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(999), "999 B");
        assert_eq!(size(4_100_000_000), "4.1 GB");
        assert_eq!(size(998_000_000), "998 MB");
        assert_eq!(size(999_600_000), "1.0 GB");
        assert_eq!(size(15_800_000_000), "16 GB");
    }

    fn phone() -> Device {
        Device::Ready {
            udid: "a".into(),
            name: "Anna’s iPhone".into(),
            version: "26.1".into(),
        }
    }

    fn photo(path: &str) -> Media {
        Media {
            size: 2_000_000,
            ..Media::at(path, "2026-09-02 15:04:11")
        }
    }

    /// The state with this iPhone listed, and /tmp/x opened with these facts.
    fn state(devices: Vec<Device>, keys: HashSet<crate::state::Key>) -> State {
        let mut state = State::new(None, None, HashMap::new(), true);
        state.heard(Devices::Listed(devices));
        let opened = state.choose_destination("/tmp/x".into()).folder.unwrap();
        state.folder_read(
            opened,
            Ok(FolderFacts {
                keys,
                last: None,
                free: u64::MAX,
                network: false,
                settings: Settings::default(),
            }),
        );
        state
    }

    fn read(state: &mut State, media: Vec<Media>, undated: Option<&str>) {
        let ticket = ticket(state);
        state.roll_read(
            ticket,
            Ok(Walked {
                media,
                undated: undated.map(String::from),
                missed: 0,
                favorites_available: true,
            }),
        );
    }

    /// The reading that is waited for, asked for again.
    fn ticket(state: &mut State) -> u64 {
        state.rescan().reading.expect("a reading is waited for").1
    }

    fn now(state: &State) -> Step {
        step(&state.view())
    }

    #[test]
    fn it_waits_for_a_person_and_says_what_for() {
        let idle = |state: &State| match now(state) {
            Step::Wait { line, idle: true } => line,
            other => panic!("{other:?}"),
        };

        assert_eq!(idle(&state(vec![], HashSet::new())), NO_IPHONE);

        let waiting = |need| {
            state(
                vec![Device::Waiting {
                    udid: "a".into(),
                    need,
                }],
                HashSet::new(),
            )
        };
        assert!(idle(&waiting(Need::Trust)).contains("Tap Trust"));
        assert!(idle(&waiting(Need::Unlock)).contains("Unlock"));
        assert!(idle(&waiting(Need::Replug)).contains("plug it in again"));

        let mut unavailable = State::new(None, None, HashMap::new(), true);
        unavailable.heard(Devices::Unavailable {
            reason: "usbmuxd is unreachable".into(),
        });
        assert!(idle(&unavailable).contains("usbmuxd is unreachable"));

        // Locked after it was trusted: the camera roll will not open.
        let mut locked = state(vec![phone()], HashSet::new());
        let at = ticket(&mut locked);
        locked.roll_read(at, Err(Need::Unlock));
        assert!(idle(&locked).contains("Unlock the iPhone"));
    }

    /// Reading is work, not waiting for somebody: it is not what --wait
    /// limits.
    #[test]
    fn reading_the_camera_roll_is_not_waiting_for_a_person() {
        let state = state(vec![phone()], HashSet::new());
        assert_eq!(
            now(&state),
            Step::Wait {
                line: "Reading the camera roll.".into(),
                idle: false
            }
        );
    }

    #[test]
    fn it_starts_once_there_is_something_new_and_says_how_much() {
        let mut state = state(vec![phone()], HashSet::new());
        read(
            &mut state,
            vec![
                photo("/DCIM/100APPLE/IMG_0001.HEIC"),
                photo("/DCIM/100APPLE/IMG_0002.HEIC"),
            ],
            None,
        );

        assert_eq!(
            now(&state),
            Step::Go {
                line: "Importing 2 photos and videos from Anna’s iPhone into /tmp/x: \
                       2 files, 4.0 MB."
                    .into()
            }
        );
        // And the import it announces is one the state starts.
        assert!(state.start_import().is_some());
    }

    #[test]
    fn nothing_new_ends_well() {
        let file = photo("/DCIM/100APPLE/IMG_0001.HEIC");
        let mut state = state(vec![phone()], HashSet::from([key(&file)]));
        read(&mut state, vec![file], None);

        assert!(
            matches!(now(&state), Step::End { code: DONE, line } if line.starts_with("Up to date"))
        );
    }

    /// As the window: no import while nobody knows which photos are hidden.
    #[test]
    fn it_does_not_start_an_import_the_state_would_refuse() {
        let unread = |settings: Vec<Setting>| {
            let mut state = state(vec![phone()], HashSet::new());
            for setting in settings {
                state.setting_saved(std::path::Path::new("/tmp/x"), setting);
            }
            read(
                &mut state,
                vec![photo("/DCIM/100APPLE/IMG_0001.HEIC")],
                Some("Photos.sqlite: cannot open it"),
            );
            state
        };
        let taken = || Setting::Takes(Takes::EVERYTHING.with_hidden(true));

        // Left on the iPhone, and kept apart.
        for settings in [vec![], vec![taken(), Setting::HiddenPlace(Place::Folder)]] {
            let mut state = unread(settings);
            assert!(matches!(
                now(&state),
                Step::End { code: NOT_STARTED, line } if line.contains("which photos are hidden")
            ));
            assert!(state.start_import().is_none());
        }

        let mut with_the_rest = unread(vec![taken()]);
        assert!(matches!(now(&with_the_rest), Step::Go { .. }));
        assert!(with_the_rest.start_import().is_some());
    }

    /// An iPhone the app has not imported from is not sent to a folder it
    /// was never given.
    #[test]
    fn an_iphone_with_no_folder_is_not_imported_anywhere() {
        let mut state = State::new(None, None, HashMap::new(), true);
        state.heard(Devices::Listed(vec![phone()]));
        assert!(matches!(state.folder, Folder::Unset { .. }));

        assert!(matches!(
            now(&state),
            Step::End { code: NOT_STARTED, line } if line.contains("--to <folder>")
        ));
    }

    #[test]
    fn a_folder_that_cannot_be_used_ends_it() {
        let mut state = State::new(None, None, HashMap::new(), true);
        state.heard(Devices::Listed(vec![phone()]));
        let opened = state.choose_destination("/tmp/x".into()).folder.unwrap();
        state.folder_read(opened, Err("cannot find the folder".into()));

        assert!(matches!(
            now(&state),
            Step::End { code: NOT_STARTED, line } if line.contains("cannot find the folder")
        ));
    }

    #[test]
    fn it_ends_with_0_only_when_everything_was_imported() {
        let report = |imported, end, trouble: bool| Report {
            imported,
            bytes: 0,
            seconds: 0,
            end,
            trouble: trouble
                .then(|| crate::state::Trouble(vec![("IMG_0001.HEIC".into(), "timed out".into())])),
            details: String::new(),
            newest: Vec::new(),
            udid: "a".into(),
            name: String::new(),
        };
        let failed = || End::Failed {
            reason: "Another import is writing into this folder.".into(),
        };

        assert_eq!(ended(&report(312, End::Done, false)), DONE);
        // A run that had nothing left to fetch is done too.
        assert_eq!(ended(&report(0, End::Done, false)), DONE);
        assert_eq!(ended(&report(311, End::Done, true)), PARTLY);
        assert_eq!(ended(&report(140, End::Stopped, false)), PARTLY);
        assert_eq!(ended(&report(140, End::Full, false)), PARTLY);
        assert_eq!(ended(&report(140, End::Unplugged, false)), PARTLY);
        assert_eq!(ended(&report(97, failed(), false)), PARTLY);
        assert_eq!(ended(&report(0, failed(), false)), NOT_STARTED);
        assert_eq!(ended(&report(0, End::Busy, false)), NOT_STARTED);
    }

    #[test]
    fn a_running_copy_says_how_far_it_is() {
        let mut state = state(vec![phone()], HashSet::new());
        read(
            &mut state,
            vec![photo("/DCIM/100APPLE/IMG_0001.HEIC")],
            None,
        );
        assert_eq!(progress(&state), None);

        state.start_import().unwrap();
        state.progress(crate::state::Progress {
            done: 141,
            total: 312,
            bytes: 451,
            total_bytes: 998,
            eta: Some(118),
            latest: None,
        });
        assert_eq!(
            progress(&state).as_deref(),
            Some("   45%  141 of 312, about 2 minutes left")
        );
    }
}

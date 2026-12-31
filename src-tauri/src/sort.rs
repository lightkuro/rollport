//! Hidden photos imported before the folder kept them apart, moved to where
//! it keeps them now.
//!
//! Three things have to agree before a file is touched. The iPhone says the
//! photo is in its Hidden album. The folder's own record says that file was
//! imported here. And the file under the name the folder gave it has the
//! photo's size and date. Then it is renamed into the folder's place for
//! hidden photos: nothing is copied, nothing is written over, nothing is
//! deleted, and nothing on the iPhone changes. A file somebody renamed or
//! moved since is not found, and stays where it is.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

use serde::Serialize;

use crate::{
    Context,
    library::read_folder,
    phone::{lock_folder, reserve, suffixed},
    state::{FolderFacts, Key, Media, Place, Sorting, check_name, here, items, key, render, stem},
};

/// One file to move: where the folder has it, and where it keeps such files.
pub struct Move<'a> {
    pub file: &'a Media,
    pub from: PathBuf,
    pub to: PathBuf,
}

/// The files of one photo that move: a Live Photo's still and clip, a photo
/// and its edits. They move together, and get one suffix, as an import gives
/// them: other apps take a still and its clip for a pair only while their
/// names match.
pub struct Group<'a> {
    pub moves: Vec<Move<'a>>,
    /// The suffix of a file of this photo that is where it belongs already.
    suffix: Option<usize>,
}

/// What a look at the folder found.
#[derive(Default)]
pub struct Plan<'a> {
    pub groups: Vec<Group<'a>>,
    /// Hidden files the folder imported that are under none of the names it
    /// would have given them: renamed, moved or deleted since.
    pub lost: usize,
}

impl<'a> Plan<'a> {
    fn moves(&self) -> impl Iterator<Item = &Move<'a>> {
        self.groups.iter().flat_map(|group| &group.moves)
    }
}

/// What the window is told there is to move.
#[derive(Serialize, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Earlier {
    pub files: usize,
    /// Photos and videos, as `Batch::items` counts them.
    pub items: usize,
    pub lost: usize,
}

/// What a sort did. The first file that would not move is named, as the
/// first one an import left is.
#[derive(Serialize, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Sorted {
    pub files: usize,
    pub items: usize,
    pub failed: usize,
    pub name: String,
    pub reason: String,
}

/// How far past a taken name the search goes. Few folders get past the first.
const SUFFIXES: usize = 50;

/// The file at `path`, or under the suffix its name got when that was taken,
/// that has this size and one of these dates. The files of one photo share a
/// suffix, so a name can be passed over because a partner's was taken: the
/// search goes on while either is there.
fn found(path: &Path, partners: &[PathBuf], size: u64, dates: &[i64]) -> Option<(PathBuf, usize)> {
    for n in 0..=SUFFIXES {
        let candidate = suffixed(path, n);

        match fs::symlink_metadata(&candidate) {
            Ok(on_disk) if same(&on_disk, size, dates) => return Some((candidate, n)),
            Ok(_) => {}
            Err(_) if partners.iter().any(|path| suffixed(path, n).exists()) => {}
            Err(_) => return None,
        }
    }

    None
}

/// Whether a file on disk is that one from the phone: a file, of the same
/// size, dated with one of its times. To the second either way, because a
/// FAT drive keeps a file's time to two.
fn same(on_disk: &fs::Metadata, size: u64, dates: &[i64]) -> bool {
    on_disk.is_file()
        && on_disk.len() == size
        && on_disk.modified().is_ok_and(|when| {
            let second = chrono::DateTime::<chrono::Utc>::from(when).timestamp();
            dates.iter().any(|date| (second - date).abs() <= 1)
        })
}

/// The hidden files of this camera roll the folder imported and has
/// somewhere other than where it keeps hidden photos now.
pub fn plan<'a>(
    media: &'a [Media],
    keys: &HashSet<Key>,
    destination: &Path,
    layout: &str,
    place: Place,
) -> Plan<'a> {
    let mut plan = Plan::default();

    // Only a folder that keeps hidden photos apart has a place to move
    // them to.
    if !place.apart() {
        return plan;
    }

    // When each photo or video was written on the phone. An older version,
    // and an import that could not read Photos' record, named a Live
    // Photo's clip by that time of its still.
    let written: HashMap<String, chrono::NaiveDateTime> = media
        .iter()
        .filter(|file| !file.rides_along())
        .map(|file| (stem(&file.path), file.mtime))
        .collect();

    // By photo, in the order of the camera roll.
    let mut photos: Vec<Vec<&Media>> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for file in media.iter().filter(|file| file.hidden) {
        let index = *at.entry(file.owner()).or_insert_with(|| {
            photos.push(Vec::new());
            photos.len() - 1
        });
        photos[index].push(file);
    }

    // No file is moved twice, should two on the phone look alike.
    let mut taken = HashSet::new();

    for photo in &photos {
        let mut group = Group {
            moves: Vec::new(),
            suffix: None,
        };

        for &file in photo.iter().filter(|file| keys.contains(&key(file))) {
            // A file's name in the folder, by when it was taken, and by when
            // it was written, as a version that dated files so named it.
            let named = |file: &Media, when: chrono::NaiveDateTime| {
                let rendered = render(layout, &file.name, when);
                check_name(&rendered).is_ok().then_some(rendered)
            };
            let before = |file: &Media| {
                if file.is_live_video() {
                    written.get(&stem(&file.path)).copied()
                } else {
                    Some(file.mtime)
                }
            };

            let Some(rendered) = named(file, file.taken.naive_local()) else {
                continue;
            };
            let dates: Vec<i64> = [
                Some(file.taken.timestamp()),
                Some(file.mtime.and_utc().timestamp()),
                before(file).map(|when| when.and_utc().timestamp()),
            ]
            .into_iter()
            .flatten()
            .collect();

            let partners: Vec<&Media> = photo
                .iter()
                .copied()
                .filter(|other| other.path != file.path)
                .collect();
            // Looks at one place, by either name.
            let held = |place: Place, written: bool| {
                let name = |file: &Media| {
                    if written {
                        before(file).and_then(|when| named(file, here(when).naive_local()))
                    } else {
                        named(file, file.taken.naive_local())
                    }
                    .map(|rendered| destination.join(place.of(&rendered)))
                };
                let beside: Vec<PathBuf> =
                    partners.iter().filter_map(|other| name(other)).collect();
                found(&name(file)?, &beside, file.size, &dates)
            };

            // Where it belongs already.
            if let Some((_, n)) = held(place, false) {
                group.suffix.get_or_insert(n);
                continue;
            }

            // Every other place an answer about hidden photos has put it.
            let from = [false, true]
                .into_iter()
                .flat_map(|written| Place::ALL.map(|place| (place, written)))
                .filter_map(|(place, written)| held(place, written))
                .map(|(path, _)| path)
                .find(|path| !taken.contains(path));

            match from {
                Some(from) => {
                    taken.insert(from.clone());
                    group.moves.push(Move {
                        file,
                        from,
                        to: destination.join(place.of(&rendered)),
                    });
                }
                None => plan.lost += 1,
            }
        }

        if !group.moves.is_empty() {
            plan.groups.push(group);
        }
    }

    plan
}

/// Reserve the names of these files with this suffix, as an import reserves
/// its own: by making them. None when one is taken; then none is kept.
fn claim(moves: &[Move], n: usize) -> std::io::Result<Option<Vec<PathBuf>>> {
    let mut names: Vec<PathBuf> = Vec::new();
    let let_go = |names: &[PathBuf]| {
        for name in names {
            let _ = fs::remove_file(name);
        }
    };

    for step in moves {
        let name = suffixed(&step.to, n);
        match reserve(&name) {
            Ok(true) => names.push(name),
            Ok(false) => {
                let_go(&names);
                return Ok(None);
            }
            Err(e) => {
                let_go(&names);
                return Err(e);
            }
        }
    }

    Ok(Some(names))
}

/// Move the files of one photo, never onto another file, and all of them or
/// none. A rename moves a file whole or not at all; when one fails, those
/// before it are put back. Answers how many moved: all, or none and why,
/// or the few that could not be put back.
fn carry(group: &Group) -> (usize, Option<String>) {
    let names = || -> Result<Vec<PathBuf>, String> {
        for step in &group.moves {
            if let Some(parent) = step.to.parent() {
                fs::create_dir_all(parent).doing("cannot make the folder")?;
            }
        }
        // Beside a file of the same photo that is there already, if it can
        // have that suffix.
        for n in group.suffix.into_iter().chain(0..) {
            if let Some(names) = claim(&group.moves, n).doing("cannot make room for the file")? {
                return Ok(names);
            }
        }
        unreachable!()
    };
    let names = match names() {
        Ok(names) => names,
        Err(reason) => return (0, Some(reason)),
    };

    for (index, (step, to)) in group.moves.iter().zip(&names).enumerate() {
        let Err(e) = fs::rename(&step.from, to) else {
            continue;
        };

        // The names reserved for files that never came.
        for name in &names[index..] {
            let _ = fs::remove_file(name);
        }
        let mut stayed = 0;
        for (step, to) in group.moves.iter().zip(&names).take(index) {
            // Its old name was free a moment ago; not written over if not.
            if step.from.exists() || fs::rename(to, &step.from).is_err() {
                stayed += 1;
            }
        }

        let reason = match e.kind() {
            std::io::ErrorKind::CrossesDevices => {
                "its Hidden folder is on another disk, and files are only moved within one".into()
            }
            _ => format!("cannot move the file: {e}"),
        };
        return (stayed, Some(reason));
    }

    (names.len(), None)
}

/// What there is to move, by what the folder says about itself now.
fn look<'a>(sorting: &'a Sorting, facts: &FolderFacts) -> Result<Plan<'a>, String> {
    // Another window can have changed it since this one read it: then the
    // question that was answered named another place.
    if facts.settings.hidden_place != sorting.place {
        return Err("Where this folder puts hidden photos changed. Check again.".into());
    }

    Ok(plan(
        &sorting.media,
        &facts.keys,
        &sorting.path,
        &facts.settings.layout,
        sorting.place,
    ))
}

/// How much there is to move. Only looks.
pub fn count(sorting: &Sorting) -> Result<Earlier, String> {
    let plan = look(sorting, &read_folder(&sorting.path)?)?;

    Ok(Earlier {
        files: plan.moves().count(),
        items: items(plan.moves().map(|step| step.file)),
        lost: plan.lost,
    })
}

/// Move them. The folder is held as an import holds it, so neither writes
/// into it while the other does, and looked at again under that hold: what
/// is moved is what is there now. Answers what it did, and every file that
/// would not move with what it said.
pub fn run(sorting: &Sorting) -> Result<(Sorted, Vec<(String, String)>), String> {
    let Some(_lock) = lock_folder(&sorting.path)? else {
        return Err("Another import is running. Try again when it finishes.".into());
    };

    let plan = look(sorting, &read_folder(&sorting.path)?)?;

    let mut done = Sorted::default();
    let mut failed = Vec::new();

    for group in &plan.groups {
        let (moved, reason) = carry(group);
        done.files += moved;
        done.items += usize::from(reason.is_none());
        if let Some(reason) = reason {
            for step in group.moves.iter().skip(moved) {
                failed.push((step.file.name.clone(), reason.clone()));
            }
        }
    }

    let (name, reason) = failed.first().cloned().unwrap_or_default();
    done.failed = failed.len();
    done.name = name;
    done.reason = reason;

    Ok((done, failed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        library::Library,
        phone::stamp,
        state::{Kind, Setting, Settings, Takes, Walked},
    };

    const LAYOUT: &str = "{taken:%Y}/{taken:%m}/{name}";

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rollport-sort-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A file of the camera roll, 42 bytes, taken on 2 September 2026.
    fn photo(path: &str, hidden: bool) -> Media {
        Media {
            size: 42,
            hidden,
            ..Media::at(path, "2026-09-02 15:04:11")
        }
    }

    /// Put a file in the folder as an import does: its bytes, its date.
    fn put(dir: &Path, place: &str, file: &Media) -> PathBuf {
        let path = dir.join(place);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, vec![7; file.size as usize]).unwrap();
        stamp(&path, file.taken).unwrap();
        path
    }

    fn keys(media: &[Media]) -> HashSet<Key> {
        media.iter().map(key).collect()
    }

    /// Every file under the folder, by its place in it.
    fn listing(dir: &Path) -> Vec<String> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, root, out);
                } else {
                    let place = path.strip_prefix(root).unwrap().to_string_lossy();
                    out.push(place.replace('\\', "/"));
                }
            }
        }

        let mut out = Vec::new();
        walk(dir, dir, &mut out);
        out.sort();
        out
    }

    fn places(plan: &Plan, dir: &Path) -> Vec<(String, String)> {
        let within = |path: &Path| {
            path.strip_prefix(dir)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        };
        plan.moves()
            .map(|step| (within(&step.from), within(&step.to)))
            .collect()
    }

    fn carry_all(plan: &Plan) {
        for group in &plan.groups {
            assert_eq!(carry(group), (group.moves.len(), None));
        }
    }

    /// The hidden photo goes to the folder's Hidden place with its bytes and
    /// its date; the one that is not hidden, and one the folder never
    /// imported, stay.
    #[test]
    fn a_hidden_photo_imported_with_the_rest_moves_to_the_hidden_folder() {
        let dir = folder("moves");
        let plain = photo("/DCIM/100APPLE/IMG_0001.HEIC", false);
        let secret = photo("/DCIM/100APPLE/IMG_0002.HEIC", true);
        // Hidden on the phone and lying in the folder, but put there by
        // somebody else: the folder has no record of importing it.
        let unknown = photo("/DCIM/100APPLE/IMG_0003.HEIC", true);
        let media = [plain.clone(), secret.clone(), unknown.clone()];
        let imported = keys(&[plain.clone(), secret.clone()]);

        put(&dir, "2026/09/IMG_0001.HEIC", &plain);
        let was = put(&dir, "2026/09/IMG_0002.HEIC", &secret);
        put(&dir, "2026/09/IMG_0003.HEIC", &unknown);
        let dated = fs::metadata(&was).unwrap().modified().unwrap();

        let planned = plan(&media, &imported, &dir, LAYOUT, Place::Folder);
        assert_eq!(
            places(&planned, &dir),
            [(
                "2026/09/IMG_0002.HEIC".to_string(),
                "Hidden/2026/09/IMG_0002.HEIC".to_string()
            )]
        );
        assert_eq!(planned.lost, 0);

        carry_all(&planned);
        assert_eq!(
            listing(&dir),
            [
                "2026/09/IMG_0001.HEIC",
                "2026/09/IMG_0003.HEIC",
                "Hidden/2026/09/IMG_0002.HEIC"
            ]
        );
        let now = dir.join("Hidden/2026/09/IMG_0002.HEIC");
        assert_eq!(fs::read(&now).unwrap(), vec![7; 42]);
        assert_eq!(fs::metadata(&now).unwrap().modified().unwrap(), dated);

        // Done once, there is nothing left to do.
        let again = plan(&media, &imported, &dir, LAYOUT, Place::Folder);
        assert!(again.groups.is_empty());
        assert_eq!(again.lost, 0);

        let _ = fs::remove_dir_all(&dir);
    }

    /// A Hidden folder inside each month, and a folder that changes its
    /// mind from one Hidden folder to one per month.
    #[test]
    fn it_goes_where_the_folder_keeps_hidden_photos_now() {
        let dir = folder("inside");
        let secret = photo("/DCIM/100APPLE/IMG_0002.HEIC", true);
        let media = [secret.clone()];
        let imported = keys(&media);
        put(&dir, "2026/09/IMG_0002.HEIC", &secret);

        let planned = plan(&media, &imported, &dir, LAYOUT, Place::Inside);
        carry_all(&planned);
        assert_eq!(listing(&dir), ["2026/09/Hidden/IMG_0002.HEIC"]);

        let planned = plan(&media, &imported, &dir, LAYOUT, Place::Folder);
        carry_all(&planned);
        assert_eq!(listing(&dir), ["Hidden/2026/09/IMG_0002.HEIC"]);

        // A layout that makes no folders has the one Hidden folder.
        let flat = folder("flat");
        put(&flat, "IMG_0002.HEIC", &secret);
        let planned = plan(&media, &imported, &flat, "{name}", Place::Inside);
        carry_all(&planned);
        assert_eq!(listing(&flat), ["Hidden/IMG_0002.HEIC"]);

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&flat);
    }

    /// A folder that keeps hidden photos with the rest, or leaves them on
    /// the iPhone, has nowhere to move them.
    #[test]
    fn nothing_moves_in_a_folder_that_does_not_keep_hidden_photos_apart() {
        let dir = folder("apart");
        let secret = photo("/DCIM/100APPLE/IMG_0002.HEIC", true);
        let media = [secret.clone()];
        let imported = keys(&media);
        put(&dir, "Hidden/2026/09/IMG_0002.HEIC", &secret);

        let planned = plan(&media, &imported, &dir, LAYOUT, Place::With);
        assert!(planned.groups.is_empty());
        assert_eq!(planned.lost, 0);

        let _ = fs::remove_dir_all(&dir);
    }

    /// A file of another size or another day under the photo's name is not
    /// the photo, and one that is gone is gone: both are counted, neither
    /// is touched.
    #[test]
    fn a_file_that_is_not_the_photo_stays_and_is_counted() {
        let dir = folder("lost");
        let resized = photo("/DCIM/100APPLE/IMG_0002.HEIC", true);
        let redated = photo("/DCIM/100APPLE/IMG_0003.HEIC", true);
        let gone = photo("/DCIM/100APPLE/IMG_0004.HEIC", true);
        let media = [resized.clone(), redated.clone(), gone.clone()];
        let imported = keys(&media);

        // Edited on the computer since: another size.
        put(
            &dir,
            "2026/09/IMG_0002.HEIC",
            &Media {
                size: 41,
                ..resized.clone()
            },
        );
        // Saved again a minute later: another date.
        put(
            &dir,
            "2026/09/IMG_0003.HEIC",
            &Media {
                taken: redated.taken + chrono::Duration::seconds(60),
                ..redated.clone()
            },
        );

        let planned = plan(&media, &imported, &dir, LAYOUT, Place::Folder);
        assert!(planned.groups.is_empty());
        assert_eq!(planned.lost, 3);
        assert_eq!(
            listing(&dir),
            ["2026/09/IMG_0002.HEIC", "2026/09/IMG_0003.HEIC"]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    /// A drive that keeps a file's time to two seconds still has the photo.
    #[test]
    fn a_date_the_drive_rounded_is_still_the_date() {
        let dir = folder("fat");
        let secret = photo("/DCIM/100APPLE/IMG_0002.HEIC", true);
        let media = [secret.clone()];
        let imported = keys(&media);

        for off in [-1, 1] {
            let rounded = Media {
                taken: secret.taken + chrono::Duration::seconds(off),
                ..secret.clone()
            };
            let path = put(&dir, "2026/09/IMG_0002.HEIC", &rounded);
            let planned = plan(&media, &imported, &dir, LAYOUT, Place::Folder);
            assert_eq!(planned.moves().count(), 1, "{off}");
            fs::remove_file(path).unwrap();
        }

        // Two seconds is another moment.
        let other = Media {
            taken: secret.taken + chrono::Duration::seconds(2),
            ..secret.clone()
        };
        put(&dir, "2026/09/IMG_0002.HEIC", &other);
        let planned = plan(&media, &imported, &dir, LAYOUT, Place::Folder);
        assert!(planned.groups.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    /// Nothing is written over. A name in the Hidden folder that another
    /// file has is left to it, and the photo gets a number.
    #[test]
    fn a_file_is_never_moved_onto_another() {
        let dir = folder("clash");
        let secret = photo("/DCIM/100APPLE/IMG_0002.HEIC", true);
        let media = [secret.clone()];
        let imported = keys(&media);
        put(&dir, "2026/09/IMG_0002.HEIC", &secret);

        // Somebody else's file, under the name the photo would get.
        let theirs = dir.join("Hidden/2026/09/IMG_0002.HEIC");
        fs::create_dir_all(theirs.parent().unwrap()).unwrap();
        fs::write(&theirs, b"not the photo").unwrap();

        let planned = plan(&media, &imported, &dir, LAYOUT, Place::Folder);
        carry_all(&planned);

        assert_eq!(fs::read(&theirs).unwrap(), b"not the photo");
        assert_eq!(
            listing(&dir),
            [
                "Hidden/2026/09/IMG_0002.HEIC",
                "Hidden/2026/09/IMG_0002_1.HEIC"
            ]
        );
        assert_eq!(
            fs::read(dir.join("Hidden/2026/09/IMG_0002_1.HEIC")).unwrap(),
            vec![7; 42]
        );

        // Under its number it is where it belongs.
        let again = plan(&media, &imported, &dir, LAYOUT, Place::Folder);
        assert!(again.groups.is_empty());
        assert_eq!(again.lost, 0);

        let _ = fs::remove_dir_all(&dir);
    }

    /// Two photos named alike: the second was imported under a number, and
    /// is found under it. The first, which is not hidden, stays.
    #[test]
    fn a_photo_imported_under_a_number_is_found_under_it() {
        let dir = folder("numbered");
        let first = Media {
            size: 40,
            ..photo("/DCIM/100APPLE/IMG_0001.HEIC", false)
        };
        let second = photo("/DCIM/101APPLE/IMG_0001.HEIC", true);
        let media = [first.clone(), second.clone()];
        let imported = keys(&media);

        put(&dir, "IMG_0001.HEIC", &first);
        put(&dir, "IMG_0001_1.HEIC", &second);

        let planned = plan(&media, &imported, &dir, "{name}", Place::Folder);
        assert_eq!(
            places(&planned, &dir),
            [(
                "IMG_0001_1.HEIC".to_string(),
                "Hidden/IMG_0001.HEIC".to_string()
            )]
        );
        carry_all(&planned);
        assert_eq!(listing(&dir), ["Hidden/IMG_0001.HEIC", "IMG_0001.HEIC"]);
        assert_eq!(fs::metadata(dir.join("IMG_0001.HEIC")).unwrap().len(), 40);

        let _ = fs::remove_dir_all(&dir);
    }

    /// A Live Photo is its still and its clip, and an edit is a file of its
    /// own: all of a hidden photo goes, and counts as one.
    #[test]
    fn all_of_a_hidden_live_photo_moves_and_counts_as_one() {
        let dir = folder("live");
        let still = Media {
            kind: Kind::LivePhoto,
            ..photo("/DCIM/100APPLE/IMG_0002.HEIC", true)
        };
        let clip = Media {
            kind: Kind::LiveVideo,
            size: 99,
            ..photo("/DCIM/100APPLE/IMG_0002.MOV", true)
        };
        let edit = Media {
            name: "IMG_E0002.JPG".into(),
            size: 77,
            ..photo(
                "/PhotoData/Mutations/DCIM/100APPLE/IMG_0002/Adjustments/FullSizeRender.jpg",
                true,
            )
        };
        let media = [still.clone(), clip.clone(), edit.clone()];
        let imported = keys(&media);

        put(&dir, "2026/09/IMG_0002.HEIC", &still);
        put(&dir, "2026/09/IMG_0002.MOV", &clip);
        put(&dir, "2026/09/IMG_E0002.JPG", &edit);

        let planned = plan(&media, &imported, &dir, LAYOUT, Place::Inside);
        assert_eq!(planned.moves().count(), 3);
        assert_eq!(items(planned.moves().map(|step| step.file)), 1);
        carry_all(&planned);
        assert_eq!(
            listing(&dir),
            [
                "2026/09/Hidden/IMG_0002.HEIC",
                "2026/09/Hidden/IMG_0002.MOV",
                "2026/09/Hidden/IMG_E0002.JPG"
            ]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    /// An older version, and an import that could not read Photos' record,
    /// named and dated files by when they were written on the phone, and a
    /// Live Photo's clip by when its still was. They are found under those
    /// names, and get the name the folder gives them now.
    #[test]
    fn files_named_by_when_they_were_written_are_found() {
        let dir = folder("written");
        let at =
            |text: &str| chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").unwrap();
        // Taken in September, written on the phone in November: restored
        // from a backup, say.
        let still = Media {
            kind: Kind::LivePhoto,
            mtime: at("2026-11-05 10:00:00"),
            ..photo("/DCIM/100APPLE/IMG_0002.HEIC", true)
        };
        let clip = Media {
            kind: Kind::LiveVideo,
            size: 99,
            mtime: at("2026-11-05 10:00:07"),
            ..photo("/DCIM/100APPLE/IMG_0002.MOV", true)
        };
        let media = [still.clone(), clip.clone()];
        let imported = keys(&media);

        let written = here(still.mtime);
        let month = written.format("%Y/%m").to_string();
        for file in [&still, &clip] {
            let was = Media {
                taken: written,
                ..file.clone()
            };
            put(&dir, &format!("{month}/{}", file.name), &was);
        }

        let planned = plan(&media, &imported, &dir, LAYOUT, Place::Folder);
        assert_eq!(planned.moves().count(), 2);
        assert_eq!(planned.lost, 0);
        carry_all(&planned);
        assert_eq!(
            listing(&dir),
            [
                "Hidden/2026/09/IMG_0002.HEIC",
                "Hidden/2026/09/IMG_0002.MOV"
            ]
        );

        let again = plan(&media, &imported, &dir, LAYOUT, Place::Folder);
        assert!(again.groups.is_empty());
        assert_eq!(again.lost, 0);

        let _ = fs::remove_dir_all(&dir);
    }

    /// The whole of it, as the window asks: counted, then moved, against a
    /// folder with a library of its own; and refused while an import holds
    /// the folder.
    #[test]
    fn a_folder_is_counted_then_sorted_and_not_while_an_import_writes() {
        let dir = folder("run");
        let plain = photo("/DCIM/100APPLE/IMG_0001.HEIC", false);
        let secret = photo("/DCIM/100APPLE/IMG_0002.HEIC", true);
        let missing = photo("/DCIM/100APPLE/IMG_0003.HEIC", true);

        let library = Library::create(&dir).unwrap();
        library
            .seed_settings(&Settings {
                layout: LAYOUT.into(),
                takes: Takes::EVERYTHING.with_hidden(true),
                hidden_place: Place::Folder,
            })
            .unwrap();
        for file in [&plain, &secret, &missing] {
            library.record(file).unwrap();
        }
        drop(library);

        put(&dir, "2026/09/IMG_0001.HEIC", &plain);
        put(&dir, "2026/09/IMG_0002.HEIC", &secret);

        let sorting = Sorting {
            path: dir.clone(),
            place: Place::Folder,
            media: vec![secret.clone(), missing.clone()],
        };

        assert_eq!(
            count(&sorting),
            Ok(Earlier {
                files: 1,
                items: 1,
                lost: 1
            })
        );
        // Counting moved nothing.
        assert!(dir.join("2026/09/IMG_0002.HEIC").exists());

        // An import is writing into the folder.
        let held = lock_folder(&dir).unwrap();
        assert_eq!(
            run(&sorting).err(),
            Some("Another import is running. Try again when it finishes.".into())
        );
        assert!(dir.join("2026/09/IMG_0002.HEIC").exists());
        drop(held);

        let (sorted, failed) = run(&sorting).unwrap();
        assert_eq!(
            sorted,
            Sorted {
                files: 1,
                items: 1,
                ..Sorted::default()
            }
        );
        assert!(failed.is_empty());
        assert!(dir.join("Hidden/2026/09/IMG_0002.HEIC").exists());
        assert!(dir.join("2026/09/IMG_0001.HEIC").exists());
        assert!(!dir.join("2026/09/IMG_0002.HEIC").exists());

        assert_eq!(
            count(&sorting),
            Ok(Earlier {
                files: 0,
                items: 0,
                lost: 1
            })
        );

        // The folder still knows every file it imported.
        let facts = read_folder(&dir).unwrap();
        assert_eq!(facts.keys.len(), 3);

        let _ = fs::remove_dir_all(&dir);
    }

    /// A still and its clip share a suffix, also when only one of the names
    /// was taken: the clip is IMG_0001_1.MOV with no IMG_0001.MOV beside it.
    /// They are found so, and still share one where they go.
    #[test]
    fn a_live_photo_keeps_one_name_for_both_its_files() {
        let dir = folder("pair");
        let other = Media {
            size: 40,
            ..photo("/DCIM/100APPLE/IMG_0001.HEIC", false)
        };
        let still = Media {
            kind: Kind::LivePhoto,
            ..photo("/DCIM/101APPLE/IMG_0001.HEIC", true)
        };
        let clip = Media {
            kind: Kind::LiveVideo,
            size: 99,
            ..photo("/DCIM/101APPLE/IMG_0001.MOV", true)
        };
        let media = [other.clone(), still.clone(), clip.clone()];
        let imported = keys(&media);
        put(&dir, "IMG_0001.HEIC", &other);
        put(&dir, "IMG_0001_1.HEIC", &still);
        put(&dir, "IMG_0001_1.MOV", &clip);
        // The clip's name is taken where they go, the still's is not.
        fs::create_dir_all(dir.join("Hidden")).unwrap();
        fs::write(dir.join("Hidden/IMG_0001.MOV"), b"not the clip").unwrap();

        let planned = plan(&media, &imported, &dir, "{name}", Place::Folder);
        assert_eq!((planned.moves().count(), planned.lost), (2, 0));
        carry_all(&planned);
        assert_eq!(
            listing(&dir),
            [
                "Hidden/IMG_0001.MOV",
                "Hidden/IMG_0001_1.HEIC",
                "Hidden/IMG_0001_1.MOV",
                "IMG_0001.HEIC"
            ]
        );
        let again = plan(&media, &imported, &dir, "{name}", Place::Folder);
        assert_eq!((again.moves().count(), again.lost), (0, 0));

        let _ = fs::remove_dir_all(&dir);
    }

    /// When one file of a photo will not move, the others go back.
    #[test]
    fn a_photo_moves_whole_or_not_at_all() {
        let dir = folder("whole");
        let still = photo("/DCIM/100APPLE/IMG_0002.HEIC", true);
        let clip = Media {
            kind: Kind::LiveVideo,
            size: 99,
            ..photo("/DCIM/100APPLE/IMG_0002.MOV", true)
        };
        let media = [still.clone(), clip.clone()];
        put(&dir, "IMG_0002.HEIC", &still);
        let gone = put(&dir, "IMG_0002.MOV", &clip);

        let planned = plan(&media, &keys(&media), &dir, "{name}", Place::Folder);
        assert_eq!(planned.moves().count(), 2);
        fs::remove_file(gone).unwrap();

        let (moved, reason) = carry(&planned.groups[0]);
        assert_eq!(moved, 0);
        assert!(reason.is_some());
        // The still is back, and no empty name is left behind.
        assert_eq!(listing(&dir), ["IMG_0002.HEIC"]);
        assert_eq!(fs::metadata(dir.join("IMG_0002.HEIC")).unwrap().len(), 42);

        let _ = fs::remove_dir_all(&dir);
    }

    /// The way the window's button takes: what the state hands over, of a
    /// folder read from disk and a camera roll as a scan lands it.
    #[test]
    fn what_the_state_hands_over_is_enough_to_sort_by() {
        use crate::state::{Device, Devices, State};

        let dir = folder("state");
        let plain = photo("/DCIM/100APPLE/IMG_0001.HEIC", false);
        let secret = photo("/DCIM/100APPLE/IMG_0002.HEIC", true);

        // An earlier version imported both, with the default naming.
        let library = Library::create(&dir).unwrap();
        library.seed_settings(&Settings::default()).unwrap();
        library.record(&plain).unwrap();
        library.record(&secret).unwrap();
        drop(library);
        let layout = crate::state::default_layout();
        let name = |file: &Media| render(&layout, &file.name, file.taken.naive_local());
        put(&dir, &name(&plain), &plain);
        put(&dir, &name(&secret), &secret);

        let mut state = State::new(None, None, HashMap::new(), true);
        state.heard(Devices::Listed(vec![Device::Ready {
            udid: "a".into(),
            name: "iPhone".into(),
            version: "26.1".into(),
        }]));
        let opened = state.choose_destination(dir.clone()).folder.unwrap();
        state.folder_read(opened, read_folder(&dir));

        // The folder has never said: hidden photos stay on the iPhone.
        let ticket = state.rescan().reading.expect("the phone is being read").1;
        state.roll_read(
            ticket,
            Ok(Walked {
                media: vec![plain.clone(), secret.clone()],
                undated: None,
                missed: 0,
                favorites_available: true,
            }),
        );
        assert!(state.sortable().is_none());

        // Somebody says to keep them apart, and has the earlier ones moved.
        for setting in [
            Setting::Takes(Takes::EVERYTHING.with_hidden(true)),
            Setting::HiddenPlace(Place::Folder),
        ] {
            assert!(state.sortable().is_none());
            let library = Library::open(&dir).unwrap().unwrap();
            library.write_setting(&setting).unwrap();
            state.setting_saved(&dir, setting);
        }
        let sorting = state.sortable().expect("there is something to go by");
        assert_eq!(
            count(&sorting),
            Ok(Earlier {
                files: 1,
                items: 1,
                lost: 0
            })
        );
        let (sorted, failed) = run(&sorting).unwrap();
        assert_eq!((sorted.files, sorted.failed), (1, 0));
        assert!(failed.is_empty());
        assert_eq!(
            listing(&dir)
                .into_iter()
                .filter(|place| place.ends_with(".HEIC"))
                .collect::<Vec<_>>(),
            [name(&plain), format!("Hidden/{}", name(&secret))]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    /// A file that will not move is said, and stays whole where it was; the
    /// others still move.
    #[test]
    #[cfg(unix)]
    fn a_file_that_will_not_move_stays_where_it_was() {
        use std::os::unix::fs::PermissionsExt;

        let dir = folder("stuck");
        let first = photo("/DCIM/100APPLE/IMG_0002.HEIC", true);
        let second = Media {
            taken: here(
                chrono::NaiveDateTime::parse_from_str("2026-10-02 15:04:11", "%Y-%m-%d %H:%M:%S")
                    .unwrap(),
            ),
            ..photo("/DCIM/100APPLE/IMG_0003.HEIC", true)
        };

        let library = Library::create(&dir).unwrap();
        library
            .seed_settings(&Settings {
                layout: LAYOUT.into(),
                takes: Takes::EVERYTHING.with_hidden(true),
                hidden_place: Place::Folder,
            })
            .unwrap();
        library.record(&first).unwrap();
        library.record(&second).unwrap();
        drop(library);

        put(&dir, "2026/09/IMG_0002.HEIC", &first);
        put(&dir, "2026/10/IMG_0003.HEIC", &second);

        // October's Hidden place cannot be written to.
        let locked = dir.join("Hidden/2026/10");
        fs::create_dir_all(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();

        // Whoever may write anywhere is not stopped by that.
        if fs::write(locked.join("probe"), b"").is_ok() {
            let _ = fs::set_permissions(&locked, fs::Permissions::from_mode(0o755));
            let _ = fs::remove_dir_all(&dir);
            return;
        }

        let sorting = Sorting {
            path: dir.clone(),
            place: Place::Folder,
            media: vec![first.clone(), second.clone()],
        };
        let (sorted, failed) = run(&sorting).unwrap();

        assert_eq!(sorted.files, 1);
        assert_eq!(sorted.failed, 1);
        assert_eq!(sorted.name, "IMG_0003.HEIC");
        assert_eq!(failed.len(), 1);
        assert_eq!(
            fs::read(dir.join("2026/10/IMG_0003.HEIC")).unwrap(),
            vec![7; 42]
        );
        assert!(dir.join("Hidden/2026/09/IMG_0002.HEIC").exists());
        assert!(fs::read_dir(&locked).unwrap().next().is_none());

        let _ = fs::set_permissions(&locked, fs::Permissions::from_mode(0o755));
        let _ = fs::remove_dir_all(&dir);
    }
}

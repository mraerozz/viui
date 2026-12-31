//! Pointer-free song catalog. Station favorites remain owned by the stock panel.
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub station_hash: u32,
    pub category_hash: u32,
    pub track_sound_hash: u32,
    pub title: String,
    pub artist: String,
    pub duration_s: f32,
}

impl Track {
    pub fn key(station: u32, category: u32, media: u32) -> String {
        format!("{station:08x}-{category:08x}-{media:08x}")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RepeatMode {
    #[default]
    Off,
    One,
    All,
}

impl RepeatMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::One => "one",
            Self::All => "all",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaylistEntry {
    pub id: String,
    pub name: String,
    pub tracks: Vec<String>,
    pub repeat: RepeatMode,
    pub shuffle: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RadioLibrary {
    version: u32,
    pub tracks: Vec<Track>,
    pub favorites: Vec<String>,
    pub playlists: Vec<PlaylistEntry>,
}

impl Default for RadioLibrary {
    fn default() -> Self {
        Self {
            version: 1,
            tracks: vec![],
            favorites: vec![],
            playlists: vec![],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LibraryCommand {
    Favorite,
    Unfavorite(String),
    DeletePlaylist(String),
    Song(String),
    Create(String),
    Rename(String, String),
    Add(String, String),
    Remove(String, usize),
    Move(String, usize, usize),
    Play(String, usize),
    Stop,
    Repeat(RepeatMode),
    Shuffle(bool),
}

impl RadioLibrary {
    pub fn load(path: &Path) -> Result<Self, String> {
        let data = match fs::read_to_string(path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.to_string()),
        };
        let lib: Self = toml::from_str(&data).map_err(|e| e.to_string())?;
        let mut tracks = std::collections::HashSet::new();
        let mut playlists = std::collections::HashSet::new();
        if lib.version != 1
            || lib
                .playlists
                .iter()
                .any(|p| p.id.is_empty() || p.id.len() > 64 || !playlists.insert(&p.id))
            || lib.tracks.iter().any(|t| {
                !tracks.insert(&t.id)
                    || t.id != Track::key(t.station_hash, t.category_hash, t.track_sound_hash)
                    || [t.station_hash, t.category_hash, t.track_sound_hash].contains(&0)
                    || !t.duration_s.is_finite()
                    || t.duration_s < 0.
            })
        {
            return Err("unsupported version or invalid library entry".into());
        }
        Ok(lib)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let data = toml::to_string(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("toml.tmp");
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        fs::write(&tmp, data)
            .and_then(|_| fs::rename(tmp, path))
            .map_err(|e| e.to_string())
    }

    pub fn track(&self, id: &str) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn playlist(&self, id: &str) -> Option<&PlaylistEntry> {
        self.playlists.iter().find(|p| p.id == id)
    }

    // Positions are converted to zero-based indices at the scripting boundary.
    pub fn valid(
        &self,
        cmd: &LibraryCommand,
        active: Option<&str>,
        current: Option<&Track>,
    ) -> bool {
        use LibraryCommand::*;
        let known = |id: &str| self.track(id).is_some() || current.is_some_and(|t| t.id == id);
        match cmd {
            Favorite => current.is_some(),
            Song(id) => known(id),
            Create(_) | Stop => true,
            Unfavorite(id) => self.favorites.contains(id),
            DeletePlaylist(id) | Rename(id, _) => self.playlist(id).is_some(),
            Add(id, track) => self.playlist(id).is_some() && known(track),
            Remove(id, i) | Play(id, i) => self.playlist(id).is_some_and(|p| *i < p.tracks.len()),
            Move(id, i, j) => self
                .playlist(id)
                .is_some_and(|p| *i.max(j) < p.tracks.len()),
            Repeat(_) | Shuffle(_) => active.and_then(|id| self.playlist(id)).is_some(),
        }
    }

    pub fn remember(&mut self, track: Track) {
        if let Some(old) = self.tracks.iter_mut().find(|t| t.id == track.id) {
            *old = track;
        } else {
            self.tracks.push(track);
        }
    }

    pub fn edit(
        &mut self,
        cmd: LibraryCommand,
        active: Option<&str>,
        current: Option<Track>,
    ) -> Result<(), String> {
        use LibraryCommand::*;
        if !self.valid(&cmd, active, current.as_ref()) {
            return Err("invalid library action".into());
        }
        match cmd {
            Favorite => {
                let t = current.ok_or("no current song")?;
                if let Some(i) = self.favorites.iter().position(|id| *id == t.id) {
                    self.favorites.remove(i);
                } else {
                    self.favorites.push(t.id.clone());
                    self.remember(t);
                }
            }
            Unfavorite(id) => self.favorites.retain(|x| x != &id),
            DeletePlaylist(id) => self.playlists.retain(|p| p.id != id),
            Create(name) => {
                let mut n = self.playlists.len() + 1;
                while self.playlist(&format!("p{n}")).is_some() {
                    n += 1;
                }
                self.playlists.push(PlaylistEntry {
                    id: format!("p{n}"),
                    name,
                    ..Default::default()
                });
            }
            other => {
                if let Add(_, track) = &other
                    && let Some(t) = current
                    && t.id == *track
                {
                    self.remember(t);
                }
                let id = match &other {
                    Rename(id, _) | Add(id, _) | Remove(id, _) | Move(id, _, _) => id.as_str(),
                    _ => active.ok_or("no active playlist")?,
                };
                let p = self
                    .playlists
                    .iter_mut()
                    .find(|p| p.id == id)
                    .ok_or("unknown playlist")?;
                match other {
                    Rename(_, name) => p.name = name,
                    Add(_, track) => p.tracks.push(track),
                    Remove(_, i) => {
                        p.tracks.remove(i);
                    }
                    Move(_, i, j) => {
                        let track = p.tracks.remove(i);
                        p.tracks.insert(j, track);
                    }
                    Repeat(mode) => p.repeat = mode,
                    Shuffle(enabled) => p.shuffle = enabled,
                    _ => return Err("expected library edit".into()),
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn removals_validate_membership_without_a_current_song() {
        use LibraryCommand::*;
        let mut lib = RadioLibrary::default();
        lib.favorites.push("saved".into());
        lib.edit(Create("Mix".into()), None, None).unwrap();
        for cmd in [Unfavorite("saved".into()), DeletePlaylist("p1".into())] {
            lib.edit(cmd.clone(), None, None).unwrap();
            assert!(!lib.valid(&cmd, None, None));
            assert!(lib.edit(cmd, None, None).is_err());
        }
        assert_eq!(lib, RadioLibrary::default());
    }

    #[test]
    fn atomic_library_roundtrip() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("viui-library-{}-{nonce}", std::process::id()));
        let path = dir.join("radio_library.toml");
        let mut lib = RadioLibrary::load(&path).unwrap();
        let id = Track::key(u32::MAX, 0xdeadbeef, 0x80000000);
        let track = Track {
            id: id.clone(),
            station_hash: u32::MAX,
            category_hash: 0xdeadbeef,
            track_sound_hash: 0x80000000,
            title: "Song".into(),
            artist: "Artist".into(),
            duration_s: 123.5,
        };
        lib.edit(LibraryCommand::Favorite, None, Some(track))
            .unwrap();
        lib.save(&path).unwrap();
        lib.playlists.push(PlaylistEntry {
            id: "p1".into(),
            name: "Mix".into(),
            tracks: vec![id.clone(), "unavailable".into(), id],
            repeat: RepeatMode::All,
            shuffle: true,
        });
        lib.save(&path).unwrap();
        assert_eq!(RadioLibrary::load(&path).unwrap(), lib);
        assert!(!path.with_extension("toml.tmp").exists());
        let saved = lib.favorites[0].clone();
        lib.edit(LibraryCommand::Unfavorite(saved.clone()), None, None).unwrap();
        assert_eq!(lib.playlists[0].tracks[0], saved);
        lib.edit(LibraryCommand::DeletePlaylist("p1".into()), None, None).unwrap();
        lib.save(&path).unwrap();
        assert_eq!(RadioLibrary::load(&path).unwrap(), lib);
        assert!(lib.track(&saved).is_some());
        assert!(!path.with_extension("toml.tmp").exists());
        fs::create_dir(path.with_extension("toml.tmp")).unwrap();
        assert!(RadioLibrary::default().save(&path).is_err());
        assert_eq!(RadioLibrary::load(&path).unwrap(), lib);
        fs::write(&path, "broken [").unwrap();
        assert!(RadioLibrary::load(&path).is_err());
        assert!(lib.save(&path.join("bad")).is_err());
    }
}

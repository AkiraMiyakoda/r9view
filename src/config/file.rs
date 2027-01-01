// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::fs;
use std::io::ErrorKind;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;

use toml_edit::DocumentMut;
use toml_edit::Item;
use toml_edit::TableLike;
use toml_edit::Value;

use super::Config;
use super::DEFAULTS;
use super::keymap::Keymap;
use crate::Result;
use crate::i18n::LOADER;

pub fn path() -> Option<PathBuf> {
    crate::system::config_dir().map(|p| p.join("config.toml"))
}

pub(super) fn load() -> Result<Config> {
    let Some(path) = path() else {
        return Ok(Config::default());
    };
    Config::load_or_create(&path).map_err(|e| format!("{}: {e}", path.display()).into())
}

pub(super) fn set(table: &mut dyn TableLike, key: &str, value: Option<Value>) {
    let Some(mut value) = value else {
        table.remove(key);
        return;
    };
    if let Some(old) = table.get_mut(key).and_then(Item::as_value_mut) {
        *value.decor_mut() = old.decor().clone();
        *old = value;
    } else {
        table.insert(key, Item::Value(value));
    }
}

// Upgrade only in memory until an explicit save. A direction-specific
// setting takes precedence over the old shared filter.
fn parse(text: &str) -> Result<DocumentMut> {
    let mut doc: DocumentMut = text.parse()?;
    if let Some(view) = doc.get_mut("view").and_then(Item::as_table_like_mut)
        && let Some(old) = view.remove("filter")
    {
        let mut legacy = Some(old);
        for key in ["upscale_filter", "downscale_filter"] {
            if !view.contains_key(key)
                && let Some(item) = legacy.take()
            {
                // Keep the original trailing comment on just the first entry.
                legacy = item.as_str().map(|s| Item::Value(Value::from(s)));
                view.insert(key, item);
            }
        }
    }
    Ok(doc)
}

impl Config {
    pub fn load_or_create(path: &Path) -> Result<Self> {
        Self::load(path, false)
    }

    /// Fill in missing defaults without starting the viewer.
    pub fn complete(path: &Path) -> Result<()> {
        Self::load(path, true).map(drop)
    }

    fn load(path: &Path, complete: bool) -> Result<Self> {
        let (file, text) = ConfigFile::read(path)?;
        let Some(text) = text else {
            file.write(DEFAULTS)?;
            return Ok(Self::default());
        };
        let doc = parse(&text)?;
        let config = Self::read(&doc);
        if complete {
            file.write(&config.encode_document(doc)?)?;
        }
        Ok(config)
    }

    /// Re-read before editing so unrelated keys and comments survive.
    pub fn save(&self, path: &Path) -> Result<()> {
        let (file, text) = ConfigFile::read(path)?;
        let doc = parse(text.as_deref().unwrap_or(DEFAULTS))?;
        file.write(&self.encode_document(doc)?)
    }

    fn encode_document(&self, mut doc: DocumentMut) -> Result<String> {
        self.update(&mut doc)?;
        let text = doc.to_string();
        if Self::read(&text.parse()?) != *self {
            return Err("Invalid configuration".into());
        }
        Ok(text)
    }

    /// Stage both documents before replacing either one. Publish shortcuts only after success.
    pub fn save_changes(&self, original: &Self, keys: Option<&Keymap>) -> Result<()> {
        if self == original {
            return keys.map_or(Ok(()), Keymap::save);
        }

        let path = path().ok_or("No config directory")?;
        let (file, old) = ConfigFile::read(&path)?;
        let doc = parse(old.as_deref().unwrap_or(DEFAULTS))?;
        if Self::read(&doc) != *original {
            return Err(i18n_embed_fl::fl!(LOADER, "settings-changed-on-disk").into());
        }

        let config = file.stage(&self.encode_document(doc)?)?;
        if let Some(keys) = keys {
            let (bindings, updated) = keys.stage()?;
            let backup = old.as_deref().map(|text| file.stage(text)).transpose()?;
            config.commit_pair(backup, bindings)?;
            updated.install();
        } else {
            config.commit()?;
        }

        Ok(())
    }
}

pub(super) struct ConfigFile {
    path: PathBuf,
    permissions: Option<fs::Permissions>,
}

impl ConfigFile {
    // Resolve links once so the read and atomic replacement use the same path.
    // Only an absent directory entry permits creation, never a dangling link.
    pub(super) fn read(path: &Path) -> Result<(Self, Option<String>)> {
        let (path, meta) = match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_symlink() => {
                let target = fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
                let meta = fs::metadata(&target)?;
                (target, meta)
            }
            Ok(meta) => (path.to_owned(), meta),
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let file = Self {
                    path: path.to_owned(),
                    permissions: None,
                };
                return Ok((file, None));
            }
            Err(e) => return Err(e.into()),
        };
        if !meta.is_file() {
            return Err(format!("{}: not a regular file", path.display()).into());
        }

        let text = fs::read_to_string(&path)?;
        let file = Self {
            path,
            permissions: Some(meta.permissions()),
        };
        Ok((file, Some(text)))
    }

    pub(super) fn write(self, text: &str) -> Result<()> {
        self.stage(text)?.commit()
    }

    pub(super) fn stage(&self, text: &str) -> Result<Staged> {
        let dir = self.path.parent().ok_or("missing config directory")?;
        let mut builder = tempfile::Builder::new();
        if self.permissions.is_none() {
            fs::create_dir_all(dir)?;
            // Match File::create_new, including the user's umask.
            #[cfg(unix)]
            builder.permissions(fs::Permissions::from_mode(0o666));
        }

        let mut tmp = builder.tempfile_in(dir)?;
        tmp.write_all(text.as_bytes())?;
        if let Some(permissions) = self.permissions.clone() {
            tmp.as_file().set_permissions(permissions)?;
        }

        tmp.as_file().sync_all()?;
        Ok(Staged {
            tmp,
            path: self.path.clone(),
            replace: self.permissions.is_some(),
        })
    }
}

pub(super) struct Staged {
    tmp: tempfile::NamedTempFile,
    path: PathBuf,
    replace: bool,
}

impl Staged {
    pub(super) fn commit(self) -> Result<()> {
        if self.replace {
            self.tmp.persist(self.path)?;
        } else {
            self.tmp.persist_noclobber(self.path)?;
        }

        Ok(())
    }

    fn commit_pair(self, backup: Option<Self>, second: Self) -> Result<()> {
        if self.path == second.path {
            return Err("Settings and key bindings share the same file".into());
        }

        let path = self.path.clone();
        self.commit()?;
        let written = crate::system::stamp(&path);
        if let Err(error) = second.commit() {
            if written.is_none() || written != crate::system::stamp(&path) {
                return Err(format!("{error}. Cannot roll back changes to {}", path.display()).into());
            }

            let restored = match backup {
                Some(previous) => previous.commit(),
                None => fs::remove_file(&path).map_err(Into::into),
            };
            if let Err(restore) = restored {
                return Err(format!("{error}. Could not restore {}: {restore}", path.display()).into());
            }

            return Err(error);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::Filter;

    #[test]
    fn failed_second_replacement_restores_existing_or_absent_config() -> Result<()> {
        for previous in [None, Some("# original\n[view]\nmode = 'fit'\n")] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("config.toml");
            let keys = dir.path().join("keymap.toml");
            if let Some(text) = previous {
                fs::write(&path, text)?;
            }

            let (file, original) = ConfigFile::read(&path)?;
            let config = file.stage("new")?;
            let backup = original.as_deref().map(|text| file.stage(text)).transpose()?;
            let second = ConfigFile::read(&keys)?.0.stage("new")?;
            fs::write(&keys, "concurrent change")?;
            assert!(config.commit_pair(backup, second).is_err());
            assert_eq!(ConfigFile::read(&path)?.1, original);
            assert_eq!(fs::read_to_string(keys)?, "concurrent change");
        }

        Ok(())
    }

    #[test]
    fn embedded_settings_match_schema() -> Result<()> {
        let mut doc: DocumentMut = DEFAULTS.parse()?;
        let config = Config::default();
        config.update(&mut doc)?;
        assert_eq!(doc.to_string(), DEFAULTS);
        let mut encoded = DocumentMut::new();
        config.update(&mut encoded)?;
        for (name, section) in doc.iter() {
            let fields = section.as_table().unwrap();
            assert_eq!(fields.len(), encoded[name].as_table().unwrap().len(), "{name}");
        }
        Ok(())
    }

    #[test]
    fn save_preserves_user_document() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("r9view-settings-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = dir.join("r9view/config.toml");
        assert_eq!(Config::load_or_create(&path)?, Config::default());
        assert_eq!(fs::read_to_string(&path)?, DEFAULTS);
        let text = "# original\n[view]\nfilter = 'area' # custom\nextra = 42\n[future]\nkeep = true\n";
        fs::write(&path, text)?;
        let mut c = Config::load_or_create(&path)?;
        assert_eq!(c.view.upscale_filter, Filter::Area);
        assert_eq!(c.view.downscale_filter, Filter::Area);
        assert_eq!(fs::read_to_string(&path)?, text);
        c.view.upscale_filter = Filter::CatmullRom;
        c.general.font_size = Some(10.5);
        c.general.font_family = Some("Example Sans".into());
        c.view.background_color = [3, 128, 255];
        c.save(&path)?;
        let saved = fs::read_to_string(&path)?;
        for token in [
            "# original",
            "# custom",
            "extra = 42",
            "[future]",
            "keep = true",
            "#0380FF",
        ] {
            assert!(saved.contains(token), "{saved}");
        }
        assert_eq!(Config::load_or_create(&path)?, c);
        c.general.font_size = None;
        c.save(&path)?;
        assert!(!fs::read_to_string(&path)?.contains("font_size"));
        fs::write(&path, "[invalid")?;
        assert!(Config::load_or_create(&path).is_err());
        assert!(c.save(&path).is_err());
        assert_eq!(fs::read_to_string(&path)?, "[invalid");
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn save_follows_a_chain_of_links() -> Result<()> {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.toml");
        let alias = dir.path().join("current");
        let target = dir.path().join("profile.toml");
        symlink("current", &path)?;
        symlink("profile.toml", &alias)?;
        let mut config = Config::default();
        config.view.autoplay = false;
        assert!(config.save(&path).is_err());
        assert!(!target.try_exists()?);
        fs::write(&target, "# profile\n")?;
        config.save(&path)?;
        assert!(path.is_symlink() && alias.is_symlink());
        assert_eq!(Config::load_or_create(&target)?, config);
        assert!(fs::read_to_string(target)?.contains("# profile"));
        Ok(())
    }

    #[test]
    fn explicit_filter_overrides_only_its_direction() -> Result<()> {
        let doc = parse("[view]\nfilter = 'area'\nupscale_filter = 'nearest'")?;
        let config = Config::read(&doc);
        assert_eq!(config.view.upscale_filter, Filter::Nearest);
        assert_eq!(config.view.downscale_filter, Filter::Area);
        assert!(doc["view"].get("filter").is_none());
        Ok(())
    }

    #[test]
    fn bad_fields_do_not_discard_valid_neighbors() -> Result<()> {
        let config = Config::read(
            &r##"
[general]
language = "ja"
theme = "wrong"
font_size = nan
[view]
downscale_filter = "wrong"
mode = "shrink_only"
autoplay = false
background_color = "#12abEf"
[checkerboard]
size = 0
color1 = "#zzzzzz"
[prefetch]
next = 0
previous = -1
[memory]
max_frame_mib = 0
jxl_decoder_mib = 0
max_svg_mib = 0
animation_cache_mib = 0
image_cache_mib = 9223372036854775807
"##
            .parse()?,
        );
        let mut expected = Config::default();
        expected.general.language = "ja".into();
        expected.view.mode = crate::view::ViewMode::ShrinkOnly;
        expected.view.autoplay = false;
        expected.view.background_color = [18, 171, 239];
        expected.prefetch.next = 0;
        expected.memory.animation_cache_mib = 0;
        assert_eq!(config, expected);
        Ok(())
    }
}

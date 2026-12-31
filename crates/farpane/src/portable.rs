//! Portable profiles: one Mac in a `.farpane.json` file, to take to another PC. It has
//! a list of its own of what goes in, so that nothing else of a saved Mac ever does.
//! Reading one looks nothing up and changes nothing.

use std::fmt;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::marker::PhantomData;
use std::path::Path;

use farpane_session::Address;
use serde::de::{DeserializeOwned, MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer, Serialize};

use crate::connection_link::{picture_named, picture_word};
use crate::macs::Quality;
use crate::move_file::write_whole;
use crate::nearby::is_hidden;

/// What the name of such a file ends with.
pub const EXTENSION: &str = ".farpane.json";
const FORMAT: &str = "farpane";
const VERSION: u32 = 1;
const MOST_BYTES: usize = 64 * 1024;
/// In a name.
const MOST_CHARACTERS: usize = 128;
/// In an address, as UTF-8.
const MOST_ADDRESS_BYTES: usize = 512;

/// One Mac, as a file has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    /// As it is spelled, without space around it.
    pub address: String,
    pub picture: Quality,
}

/// Why a profile cannot be read or written. It repeats nothing from the file and no
/// path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileError {
    NotAFile,
    Read(io::ErrorKind),
    TooLarge,
    NotUtf8,
    /// Not JSON, or not exactly the fields of a profile, each once.
    Shape,
    NotFarpane,
    Version,
    ControlCharacter,
    NameTooLong,
    Address,
    Picture,
    /// There is a file already, and it was not to be replaced.
    Exists,
    Write(io::ErrorKind),
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotAFile => "That is not a file.",
            Self::Read(_) => "The file could not be read.",
            Self::TooLarge => "The file is larger than a profile can be.",
            Self::NotUtf8 => "The file is not UTF-8 text.",
            Self::Shape => "The file is not a Farpane profile.",
            Self::NotFarpane => "The file is not a Farpane profile.",
            Self::Version => "This Farpane cannot read that version of a profile.",
            Self::ControlCharacter => "The profile has characters that cannot be shown.",
            Self::NameTooLong => "The name in the profile is too long.",
            Self::Address => "The profile has an address that cannot be used.",
            Self::Picture => "The profile asks for a picture that Farpane does not know.",
            Self::Exists => "There is a file with this name already.",
            Self::Write(_) => "The file could not be saved.",
        })
    }
}

impl std::error::Error for ProfileError {}

/// What the file has, in its order.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    format: String,
    version: u32,
    name: String,
    address: String,
    picture: String,
}

/// What says how to read the rest.
#[derive(Deserialize)]
struct Header {
    format: String,
    version: u32,
}

/// A `T` that is written as `{...}`. Serde would also take a list of its values.
struct Object<T>(T);

impl<'de, T: DeserializeOwned> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Map<T>(PhantomData<T>);

        impl<'de, T: DeserializeOwned> Visitor<'de> for Map<T> {
            type Value = Object<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }

        from.deserialize_map(Map(PhantomData))
    }
}

pub fn parse(bytes: &[u8]) -> Result<Profile, ProfileError> {
    if bytes.len() > MOST_BYTES {
        return Err(ProfileError::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ProfileError::NotUtf8)?;
    // A later version may have other fields, so this comes first.
    let Object(header) = from_json::<Object<Header>>(text)?;
    if header.format != FORMAT {
        return Err(ProfileError::NotFarpane);
    }
    if header.version != VERSION {
        return Err(ProfileError::Version);
    }
    let Object(document) = from_json::<Object<Document>>(text)?;
    let profile = Profile {
        name: document.name,
        address: document.address,
        picture: picture_named(&document.picture).ok_or(ProfileError::Picture)?,
    };
    profile.check()?;
    Ok(profile)
}

/// Serde's own messages quote the file, so they go no further.
fn from_json<T: DeserializeOwned>(text: &str) -> Result<T, ProfileError> {
    serde_json::from_str(text).map_err(|_| ProfileError::Shape)
}

/// Reads no more of the file than a profile can have.
pub fn read(path: &Path) -> Result<Profile, ProfileError> {
    let failed = |error: io::Error| ProfileError::Read(error.kind());
    let file = File::open(path).map_err(failed)?;
    if !file.metadata().map_err(failed)?.is_file() {
        return Err(ProfileError::NotAFile);
    }
    let mut bytes = Vec::new();
    let mut start = file.take(MOST_BYTES as u64 + 1);
    start.read_to_end(&mut bytes).map_err(failed)?;
    parse(&bytes)
}

impl Profile {
    fn check(&self) -> Result<(), ProfileError> {
        // After reading, so that what was written as an escape is seen too.
        let is_shown = |text: &str| !text.chars().any(is_hidden);
        if !is_shown(&self.name) {
            return Err(ProfileError::ControlCharacter);
        }
        if self.name.chars().count() > MOST_CHARACTERS {
            return Err(ProfileError::NameTooLong);
        }
        if !is_shown(&self.address) {
            return Err(ProfileError::ControlCharacter);
        }
        // Parsing trims, and the file keeps the spelling.
        if self.address.len() > MOST_ADDRESS_BYTES || self.address.trim() != self.address {
            return Err(ProfileError::Address);
        }
        let address = self.address.parse::<Address>();
        address.map_err(|_| ProfileError::Address)?;
        Ok(())
    }

    /// The text of the file, which [`parse`] reads back as this.
    pub fn to_json(&self) -> Result<String, ProfileError> {
        self.check()?;
        let document = Document {
            format: FORMAT.into(),
            version: VERSION,
            name: self.name.clone(),
            address: self.address.clone(),
            picture: picture_word(self.picture).into(),
        };
        let text = serde_json::to_string_pretty(&document).map_err(|_| ProfileError::Shape)?;
        Ok(text + "\n")
    }
}

/// Saves it so that `path` has the whole file or is as it was. A file that is there
/// stays unless `replace` says that the user agreed to lose it.
pub fn write(profile: &Profile, path: &Path, replace: bool) -> Result<(), ProfileError> {
    let text = profile.to_json()?;
    place(path, replace, |file| file.write_all(text.as_bytes()))
}

fn place(
    path: &Path,
    replace: bool,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
) -> Result<(), ProfileError> {
    write_whole(path, replace, fill).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => ProfileError::Exists,
        kind => ProfileError::Write(kind),
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::folders::Trial;
    use crate::macs::Picture;

    const EXAMPLE: &str = r#"{
  "format": "farpane",
  "version": 1,
  "name": "Studio",
  "address": "studio.local",
  "picture": "auto"
}
"#;

    fn example() -> Profile {
        Profile {
            name: "Studio".into(),
            address: "studio.local".into(),
            picture: Quality::Auto,
        }
    }

    fn changed(from: &str, to: &str) -> Result<Profile, ProfileError> {
        assert!(EXAMPLE.contains(from), "{from}");
        parse(EXAMPLE.replacen(from, to, 1).as_bytes())
    }

    #[test]
    fn the_example_comes_back_as_it_was() {
        assert_eq!(parse(EXAMPLE.as_bytes()), Ok(example()));
        let written = example().to_json().unwrap();
        assert_eq!(parse(written.as_bytes()), Ok(example()));
        let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        assert_eq!(json(&written), json(EXAMPLE), "no field more or less");
    }

    #[test]
    fn every_picture_and_the_spelling_of_an_address_are_kept() {
        for picture in Quality::ALL {
            for (name, address) in [("", "Studio.Local.:5901"), ("\"\\ é", "[fe80::1%12]")] {
                let profile = Profile {
                    name: name.into(),
                    address: address.into(),
                    picture,
                };
                let written = profile.to_json().unwrap();
                assert_eq!(parse(written.as_bytes()), Ok(profile));
            }
        }
        let smooth = changed("\"auto\"", "\"smooth\"").unwrap();
        assert_eq!(smooth.picture, Quality::Only(Picture::High));
    }

    #[test]
    fn only_exactly_the_fields_of_a_profile_are_read() {
        use ProfileError::Shape;
        for (from, to) in [
            // Missing.
            ("\"name\": \"Studio\",", ""),
            (",\n  \"picture\": \"auto\"", ""),
            ("\"address\": \"studio.local\",", ""),
            // Unknown, and what must never come in with a file.
            ("\"name\"", "\"password\": \"x\", \"name\""),
            ("\"name\"", "\"user\": \"x\", \"name\""),
            ("\"name\"", "\"id\": \"x\", \"name\""),
            ("\"name\"", "\"verified\": true, \"name\""),
            // Builds that were never released wrote a list of addresses.
            (
                "\"address\": \"studio.local\"",
                "\"routes\": [{ \"label\": \"\", \"address\": \"studio.local\" }]",
            ),
            // Twice, also where one is spelled with an escape.
            ("\"name\"", "\"name\": \"Other\", \"name\""),
            ("\"name\"", "\"n\\u0061me\": \"Other\", \"name\""),
            ("\"version\": 1", "\"version\": 1, \"version\": 1"),
            (
                "\"address\": \"studio.local\"",
                "\"address\": \"a\", \"address\": \"b\"",
            ),
            // Of another kind.
            ("\"Studio\"", "null"),
            ("\"Studio\"", "1"),
            ("\"version\": 1", "\"version\": \"1\""),
            ("\"version\": 1", "\"version\": 1.0"),
            ("\"version\": 1", "\"version\": -1"),
            ("\"studio.local\"", "[\"studio.local\"]"),
            // More than one value, and none at all.
            ("\"picture\": \"auto\"\n}", "\"picture\": \"auto\"\n} {}"),
            ("\"picture\": \"auto\"\n}", "\"picture\": \"auto\"\n} x"),
            ("\"picture\": \"auto\"\n}", "\"picture\": \"auto\",\n}"),
            ("\"picture\": \"auto\"\n}", "\"picture\": \"auto\"\n"),
            ("{\n  \"format\"", "// note\n{\n  \"format\""),
            ("{\n  \"format\"", "\u{feff}{\n  \"format\""),
            // Half of a character.
            ("\"Studio\"", "\"\\ud800\""),
        ] {
            assert_eq!(changed(from, to), Err(Shape), "{from} -> {to}");
        }
        let list = r#"["farpane", 1, "Studio", "studio.local", "auto"]"#;
        for text in [list, "", "null", "{", "[[[[[[[["] {
            assert_eq!(parse(text.as_bytes()), Err(Shape), "{text}");
        }
        let deep = "[".repeat(60_000);
        assert_eq!(parse(deep.as_bytes()), Err(Shape));
    }

    #[test]
    fn what_a_profile_says_is_checked() {
        use ProfileError::*;
        let long = format!("\"{}\"", "a".repeat(129));
        for (from, to, why) in [
            ("\"farpane\"", "\"other\"", NotFarpane),
            ("\"version\": 1", "\"version\": 2", Version),
            ("\"version\": 1", "\"version\": 0, \"new\": {}", Version),
            ("\"Studio\"", "\"a\\u0000b\"", ControlCharacter),
            ("\"Studio\"", "\"a\\nb\"", ControlCharacter),
            ("\"Studio\"", "\"a\\u007f\"", ControlCharacter),
            ("\"Studio\"", "\"a\\u202eb\"", ControlCharacter),
            ("\"Studio\"", "\"a\\u200bb\"", ControlCharacter),
            ("\"Studio\"", "\"a\\u009b\"", ControlCharacter),
            ("\"Studio\"", "\"\\t\"", ControlCharacter),
            ("\"studio.local\"", "\"studio.local\\n\"", ControlCharacter),
            ("\"Studio\"", &long, NameTooLong),
            ("\"studio.local\"", "\" studio.local\"", Address),
            ("\"studio.local\"", "\"studio.local\\u00a0\"", Address),
            ("\"studio.local\"", "\"\"", Address),
            ("\"studio.local\"", "\"vnc://studio.local\"", Address),
            ("\"studio.local\"", "\"user@studio.local\"", Address),
            ("\"studio.local\"", "\"file:///C:/secret\"", Address),
            ("\"studio.local\"", "\"\\\\\\\\server\\\\share\"", Address),
            ("\"studio.local\"", "\"a:0\"", Address),
            ("\"auto\"", "\"high\"", Picture),
            ("\"auto\"", "\"Auto\"", Picture),
        ] {
            assert_eq!(changed(from, to), Err(why), "{from} -> {to}");
        }
        assert!(changed("\"Studio\"", &format!("\"{}\"", "é".repeat(128))).is_ok());
    }

    #[test]
    fn an_address_has_512_bytes_at_the_most() {
        let mut profile = example();
        // Only the name of a network interface can make a usable address this long.
        profile.address = format!("fe80::1%{}", "a".repeat(504));
        assert!(profile.to_json().is_ok());
        profile.address = format!("fe80::1%{}", "a".repeat(505));
        assert_eq!(profile.to_json(), Err(ProfileError::Address));
    }

    #[test]
    fn a_large_file_is_refused_before_it_is_parsed() {
        let pad = |length: usize| format!("{EXAMPLE}{}", " ".repeat(length - EXAMPLE.len()));
        assert_eq!(parse(pad(64 * 1024).as_bytes()), Ok(example()));
        let too_large = Err(ProfileError::TooLarge);
        assert_eq!(parse(pad(64 * 1024 + 1).as_bytes()), too_large);
        let trial = Trial::new();
        let folder = trial.0.clone();
        let path = folder.join("large.farpane.json");
        // Far more than is read.
        File::create(&path).unwrap().set_len(1 << 30).unwrap();
        assert_eq!(read(&path), too_large);
    }

    #[test]
    fn only_a_file_of_utf_8_is_read() {
        assert_eq!(parse(b"{\"format\":\"\xff\"}"), Err(ProfileError::NotUtf8));
        let trial = Trial::new();
        let folder = trial.0.clone();
        assert!(matches!(
            read(&folder),
            Err(ProfileError::Read(_) | ProfileError::NotAFile)
        ));
        assert_eq!(
            read(&folder.join("gone")),
            Err(ProfileError::Read(io::ErrorKind::NotFound))
        );
    }

    #[test]
    fn a_saved_file_is_replaced_only_when_told_to() {
        let trial = Trial::new();
        let folder = trial.0.clone();
        let path = folder.join("Studio.farpane.json");
        assert_eq!(write(&example(), &path, false), Ok(()));
        assert_eq!(read(&path), Ok(example()));
        let mut other = example();
        other.name = "Other".into();
        assert_eq!(write(&other, &path, false), Err(ProfileError::Exists));
        assert_eq!(read(&path), Ok(example()));
        assert_eq!(write(&other, &path, true), Ok(()));
        assert_eq!(read(&path), Ok(other));
        assert_eq!(Trial::names(&folder), ["Studio.farpane.json"]);
    }

    #[test]
    fn an_interrupted_write_leaves_no_half_file() {
        let trial = Trial::new();
        let folder = trial.0.clone();
        let path = folder.join("Studio.farpane.json");
        let interrupted = |file: &mut File| {
            file.write_all(b"{\"format\":")?;
            Err(io::ErrorKind::StorageFull.into())
        };
        let full = Err(ProfileError::Write(io::ErrorKind::StorageFull));
        assert_eq!(place(&path, false, interrupted), full);
        assert_eq!(Trial::names(&folder), [""; 0]);
        fs::write(&path, "old").unwrap();
        assert_eq!(place(&path, true, interrupted), full);
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
        assert_eq!(Trial::names(&folder), ["Studio.farpane.json"]);
    }

    #[test]
    fn nothing_is_saved_that_could_not_be_read_back() {
        let trial = Trial::new();
        let folder = trial.0.clone();
        let mut profile = example();
        profile.address = "not this".into();
        let path = folder.join("Studio.farpane.json");
        assert_eq!(write(&profile, &path, true), Err(ProfileError::Address));
        assert_eq!(Trial::names(&folder), [""; 0]);
    }
}

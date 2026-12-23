//! The menu sections a Linux desktop lists the application under, as the
//! `Categories` key of its desktop entry names them.

use serde::{Deserialize, Serialize};

/// The registry's main categories, one of which a menu files an entry by
/// (<https://specifications.freedesktop.org/menu/latest/category-registry.html>).
const MAIN: [&str; 13] = [
    "AudioVideo",
    "Audio",
    "Video",
    "Development",
    "Education",
    "Game",
    "Graphics",
    "Network",
    "Office",
    "Science",
    "Settings",
    "System",
    "Utility",
];

/// The main categories an entry names beside `AudioVideo` alone.
const OF_AUDIO_VIDEO: [&str; 2] = ["Audio", "Video"];

/// The registry's additional categories, without the ones only a desktop's own
/// entries carry (a screen saver, an applet) and without those younger than the
/// `desktop-file-validate` distributions ship (0.27): `appimagetool` runs it
/// over the entry and makes nothing of one it refuses.
const ADDITIONAL: [&str; 130] = [
    "2DGraphics",
    "3DGraphics",
    "Accessibility",
    "ActionGame",
    "Adult",
    "AdventureGame",
    "Amusement",
    "ArcadeGame",
    "Archiving",
    "Art",
    "ArtificialIntelligence",
    "Astronomy",
    "Audio",
    "AudioVideoEditing",
    "Biology",
    "BlocksGame",
    "BoardGame",
    "Building",
    "Calculator",
    "Calendar",
    "CardGame",
    "Chart",
    "Chat",
    "Chemistry",
    "Clock",
    "Compression",
    "ComputerScience",
    "ConsoleOnly",
    "Construction",
    "ContactManagement",
    "Core",
    "DDE",
    "DataVisualization",
    "Database",
    "Debugger",
    "DesktopSettings",
    "Dialup",
    "Dictionary",
    "DiscBurning",
    "Documentation",
    "Economy",
    "Electricity",
    "Electronics",
    "Email",
    "Emulator",
    "Engineering",
    "Feed",
    "FileManager",
    "FileTools",
    "FileTransfer",
    "Filesystem",
    "Finance",
    "FlowChart",
    "GNOME",
    "GTK",
    "GUIDesigner",
    "Geography",
    "Geology",
    "Geoscience",
    "HamRadio",
    "HardwareSettings",
    "History",
    "Humanities",
    "IDE",
    "IRCClient",
    "ImageProcessing",
    "InstantMessaging",
    "Java",
    "KDE",
    "KidsGame",
    "LXQt",
    "Languages",
    "Literature",
    "LogicGame",
    "Maps",
    "Math",
    "MedicalSoftware",
    "Midi",
    "Mixer",
    "Monitor",
    "Motif",
    "Music",
    "News",
    "NumericalAnalysis",
    "OCR",
    "P2P",
    "PDA",
    "PackageManager",
    "ParallelComputing",
    "Photography",
    "Physics",
    "Player",
    "Presentation",
    "Printing",
    "Profiling",
    "ProjectManagement",
    "Publishing",
    "Qt",
    "RasterGraphics",
    "Recorder",
    "RemoteAccess",
    "RevisionControl",
    "Robotics",
    "RolePlaying",
    "Scanning",
    "Security",
    "Sequencer",
    "Shooter",
    "Simulation",
    "Spirituality",
    "Sports",
    "SportsGame",
    "Spreadsheet",
    "StrategyGame",
    "TV",
    "Telephony",
    "TelephonyTools",
    "TerminalEmulator",
    "TextEditor",
    "TextTools",
    "Translation",
    "Tuner",
    "VectorGraphics",
    "Video",
    "VideoConference",
    "Viewer",
    "WebBrowser",
    "WebDevelopment",
    "WordProcessor",
    "XFCE",
];

/// The menu sections the desktop lists the application under
/// (`[linux] categories`): registered categories or the project's own, which
/// start with `X-`, one of them a main one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<String>", into = "Vec<String>")]
pub(crate) struct Categories(Vec<String>);

impl Categories {
    /// The value of the entry's `Categories` key.
    #[must_use]
    pub(crate) fn entry_value(&self) -> String {
        self.0.iter().fold(String::new(), |mut list, name| {
            list.push_str(name);
            list.push(';');
            list
        })
    }
}

/// An application that names no section is filed under the accessories.
impl Default for Categories {
    fn default() -> Self {
        Self(vec!["Utility".to_owned()])
    }
}

/// Whether `name` is a category of the project's own: `X-` and a name.
fn is_extension(name: &str) -> bool {
    name.strip_prefix("X-").is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

impl TryFrom<Vec<String>> for Categories {
    type Error = String;

    fn try_from(names: Vec<String>) -> Result<Self, String> {
        if let Some(name) = names.iter().find(|name| {
            !MAIN.contains(&name.as_str())
                && !ADDITIONAL.contains(&name.as_str())
                && !is_extension(name)
        }) {
            return Err(format!(
                "[linux] categories: `{}` is none of the registered categories an application \
                 names (https://specifications.freedesktop.org/menu/latest/) and \
                 `desktop-file-validate` 0.27 takes; one of your own starts with `X-`",
                name.escape_debug()
            ));
        }
        let names_audio_video = names.iter().any(|name| name == "AudioVideo");
        if let Some(name) = names
            .iter()
            .find(|name| OF_AUDIO_VIDEO.contains(&name.as_str()) && !names_audio_video)
        {
            return Err(format!(
                "[linux] categories: `{name}` stands beside `AudioVideo`: name both"
            ));
        }
        if !names.iter().any(|name| MAIN.contains(&name.as_str())) {
            return Err(format!(
                "[linux] categories names no main category: add one of {}",
                MAIN.join(", ")
            ));
        }
        Ok(Self(names))
    }
}

impl From<Categories> for Vec<String> {
    fn from(categories: Categories) -> Self {
        categories.0
    }
}

#[cfg(test)]
mod tests {
    use super::Categories;

    /// A menu files an entry by a main category, and `desktop-file-validate`
    /// refuses a name the registry has not: a list without the first or with
    /// the second is refused.
    #[test]
    fn categories_are_registered_and_name_a_main_one() {
        for (names, taken) in [
            (&["Office"][..], true),
            (&["TextEditor", "Utility", "X-Example"], true),
            (&["AudioVideo", "Audio", "Player"], true),
            (&["TextEditor"], false),
            (&[], false),
            (&["Audio"], false),
            (&["Office", "Video"], false),
            (&["Office", "Spreadsheets"], false),
            (&["Office", "Texteditor"], false),
            (&["Office", "Screensaver"], false),
            (&["Office", "X;Exec=evil"], false),
            (&["Office", "X-Example;Exec=evil"], false),
            (&["Office", "X-"], false),
            (&["Office", ""], false),
        ] {
            let named: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
            assert_eq!(Categories::try_from(named).is_ok(), taken, "{names:?}");
        }
        assert_eq!(Vec::from(Categories::default()), ["Utility"]);
    }
}

//! The publisher of an MSIX package: a distinguished name in the grammar the
//! manifest schema gives `Identity`'s `Publisher` (`ST_Publisher`), whose
//! pattern, attribute types included, is case-sensitive
//! (<https://learn.microsoft.com/en-us/uwp/schemas/appxpackage/appxmanifestschema/element-identity>).

use serde::{Deserialize, Serialize};

use super::Error;
use crate::build::util::xml::is_xml_name_text;

/// The most characters a publisher holds (the page the module cites).
const MAX_PUBLISHER_CHARS: usize = 8192;
/// The most characters `PublisherDisplayName` holds (`ST_DisplayName`), which
/// shows the publisher's common name
/// (<https://learn.microsoft.com/en-us/uwp/schemas/appxpackage/appxmanifestschema/element-publisherdisplayname>).
const MAX_COMMON_NAME_CHARS: usize = 256;

/// The attribute types a package publisher's names take, beside `OID.`
/// followed by an object identifier.
const ATTRIBUTE_TYPES: [&str; 20] = [
    "CN",
    "L",
    "O",
    "OU",
    "E",
    "C",
    "S",
    "STREET",
    "T",
    "G",
    "I",
    "SN",
    "DC",
    "SERIALNUMBER",
    "Description",
    "PostalCode",
    "POBox",
    "Phone",
    "X21Address",
    "dnQualifier",
];

/// The characters an unquoted value does not hold.
const UNQUOTED_STOP: [char; 8] = [',', '+', '=', '"', '<', '>', '#', ';'];

/// A package publisher: a distinguished name (`CN=Example Corp, O=Example
/// Corp, C=US`), its relative names in any order and joined by `, `, each an
/// attribute type, `=` and a value that is quoted or holds none of
/// `,+="<>#;`; inside quotes `""` stands for one `"`. One of the names is a
/// `CN`, not only white space, whose value the package shows as its
/// publisher; with several, the first. A multi-valued name (`CN=a+O=b`) is
/// none of these.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct Publisher {
    name: String,
    /// The value of the first `CN`, unquoted and unescaped.
    common_name: String,
}

impl Publisher {
    /// Check `publisher`.
    ///
    /// # Errors
    ///
    /// [`Error::Publisher`] naming the rule it breaks.
    pub(crate) fn try_new(publisher: impl Into<String>) -> Result<Self, Error> {
        let name = publisher.into();
        let refuse = |reason: String| Error::Publisher {
            publisher: name.escape_debug().to_string(),
            reason,
        };
        if !(1..=MAX_PUBLISHER_CHARS).contains(&name.chars().count()) {
            return Err(refuse(format!(
                "a publisher is 1 to {MAX_PUBLISHER_CHARS} characters"
            )));
        }
        if !is_xml_name_text(&name) {
            return Err(refuse(
                "it holds a control character, U+FFFE or U+FFFF, which no manifest carries".into(),
            ));
        }
        let names = relative_names(&name).map_err(refuse)?;
        let Some(common_name) = names
            .into_iter()
            .find_map(|(key, value)| (key == "CN").then_some(value))
        else {
            return Err(refuse(
                "it names no `CN`, the common name of the certificate's subject, which the \
                 package shows as its publisher"
                    .into(),
            ));
        };
        if common_name.trim().is_empty() {
            return Err(refuse(
                "its `CN` is only white space, and the package shows it as PublisherDisplayName"
                    .into(),
            ));
        }
        let chars = common_name.chars().count();
        if chars > MAX_COMMON_NAME_CHARS {
            return Err(refuse(format!(
                "its `CN` is {chars} characters, and the package shows it as \
                 PublisherDisplayName, which holds at most {MAX_COMMON_NAME_CHARS}"
            )));
        }
        Ok(Self { name, common_name })
    }

    /// The distinguished name as written: `Identity`'s `Publisher`.
    #[must_use]
    pub(crate) fn as_str(&self) -> &str {
        &self.name
    }

    /// The value of its `CN`, without quotes and with `""` read as `"`:
    /// `PublisherDisplayName`.
    #[must_use]
    pub(crate) fn common_name(&self) -> &str {
        &self.common_name
    }
}

impl TryFrom<String> for Publisher {
    type Error = String;

    fn try_from(publisher: String) -> Result<Self, String> {
        Self::try_new(publisher).map_err(|error| error.to_string())
    }
}

impl From<Publisher> for String {
    fn from(publisher: Publisher) -> Self {
        publisher.name
    }
}

/// The `(type, value)` pairs of the distinguished name `name`, each value
/// without its quotes and with `""` read as `"`.
fn relative_names(name: &str) -> Result<Vec<(&str, String)>, String> {
    let mut names = Vec::new();
    let mut rest = name;
    loop {
        let (key, after_key) = rest
            .split_once('=')
            .ok_or_else(|| format!("`{rest}` is not `type=value`"))?;
        if !is_attribute_type(key) {
            return Err(format!(
                "`{key}` is not an attribute type a package publisher takes"
            ));
        }
        let (value, after_value) = if let Some(quoted) = after_key.strip_prefix('"') {
            quoted_value(quoted)
                .ok_or_else(|| format!("the value of `{key}` opens a quote it never closes"))?
        } else {
            let end = after_key.find(UNQUOTED_STOP).unwrap_or(after_key.len());
            (after_key[..end].to_owned(), &after_key[end..])
        };
        if value.is_empty() {
            return Err(format!("`{key}` has an empty value"));
        }
        names.push((key, value));
        if after_value.is_empty() {
            return Ok(names);
        }
        rest = after_value.strip_prefix(", ").ok_or_else(|| {
            format!(
                "`{after_value}` follows a value: names are joined by `, `, and a value holding \
                 one of `,+=\"<>#;` is quoted"
            )
        })?;
    }
}

/// The value of a quoted string whose opening quote is consumed, `""`
/// standing for one `"`, and the text after its closing quote; `None` when
/// the quote never closes.
fn quoted_value(quoted: &str) -> Option<(String, &str)> {
    let mut value = String::new();
    let mut chars = quoted.char_indices();
    while let Some((at, c)) = chars.next() {
        if c != '"' {
            value.push(c);
            continue;
        }
        let after = &quoted[at + 1..];
        if after.starts_with('"') {
            value.push('"');
            chars.next();
            continue;
        }
        return Some((value, after));
    }
    None
}

/// Whether `key` is one of [`ATTRIBUTE_TYPES`], or `OID.` and an object
/// identifier of two or more arcs.
fn is_attribute_type(key: &str) -> bool {
    if ATTRIBUTE_TYPES.contains(&key) {
        return true;
    }
    let Some(oid) = key.strip_prefix("OID.") else {
        return false;
    };
    let arcs: Vec<&str> = oid.split('.').collect();
    arcs.len() >= 2
        && arcs.iter().all(|arc| {
            !arc.is_empty()
                && arc.chars().all(|c| c.is_ascii_digit())
                && (*arc == "0" || !arc.starts_with('0'))
        })
}

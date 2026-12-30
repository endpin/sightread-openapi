//! Media types and media ranges, as RFC 9110 section 8.3.1 writes them.
use crate::{Diagnostic, diagnostics::Code, prepare::token};
use std::{borrow::Cow, fmt, ops::Range};

/// A media type, or a media range such as `text/*`, read from one field value or key.
///
/// Type, subtype and parameter names are lowercase, and so is a `charset` value. Quoted
/// parameter values are unquoted, and parameters are ordered by name, so two spellings of
/// one media type are equal. It displays in that spelling, quoting a value only when a
/// token cannot hold it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaType {
    pub(crate) essence: String,
    parameters: Vec<(String, String)>,
}
/// How many characters at the start of `text` a token can hold.
fn token_length(text: &str) -> usize {
    text.bytes().position(|b| !token(b)).unwrap_or(text.len())
}
impl MediaType {
    /// Read `type "/" subtype *( OWS ";" OWS [ parameter ] )`. `*` is a character a type or
    /// subtype can hold, so ranges are read too. `None` for any other text, a list of media
    /// types included.
    pub fn parse(text: &str) -> Option<Self> {
        Self::read(text, None)
    }
    /// Read a `content` key of OpenAPI 3.2: as [`Self::parse`], but a parameter value that is a
    /// media type may lack its quotes, as in `multipart/related; type=text/html`, which OAS 3.2.1
    /// section 4.15.4.7 writes. No earlier edition has such a key.
    pub fn parse_key(text: &str) -> Option<Self> {
        Self::read(text, Some(&mut Vec::new()))
    }
    /// A key that [`Self::parse_key`] reads, as a `Content-Type` holds it: a value that lacks its
    /// quotes gets them (RFC 9110 section 5.6.6), and all else stays as written.
    pub fn with_quotes(key: &str) -> Cow<'_, str> {
        let mut bare = Vec::new();
        if Self::read(key, Some(&mut bare)).is_none() || bare.is_empty() {
            return key.into();
        }
        let (mut quoted, mut written) = (String::with_capacity(key.len() + 2 * bare.len()), 0);
        for value in bare {
            quoted.push_str(&key[written..value.start]);
            written = value.end;
            quoted.extend(["\"", &key[value], "\""]);
        }
        (quoted + &key[written..]).into()
    }
    /// With `bare`, a value can be a media type without quotes, and its place is added there.
    fn read(text: &str, mut bare: Option<&mut Vec<Range<usize>>>) -> Option<Self> {
        let is_token = |text: &str| !text.is_empty() && text.bytes().all(token);
        let (essence, mut rest) = text.split_once(';').unwrap_or((text, ""));
        let essence = essence.trim_end_matches([' ', '\t']);
        let (top_level, subtype) = essence.split_once('/')?;
        if !is_token(top_level) || !is_token(subtype) {
            return None;
        }
        let mut parameters = Vec::new();
        loop {
            rest = rest.trim_start_matches([' ', '\t', ';']);
            if rest.is_empty() {
                break;
            }
            let (name, after) = rest.split_once('=')?;
            let mut value = String::new();
            if let Some(quoted) = after.strip_prefix('"') {
                let mut chars = quoted.char_indices();
                loop {
                    let (at, c) = chars.next()?;
                    let c = match c {
                        '"' => {
                            rest = &quoted[at + 1..];
                            break;
                        }
                        '\\' => chars.next()?.1,
                        c => c,
                    };
                    value.push(c);
                }
            } else {
                let mut end = token_length(after);
                if let Some(bare) = &mut bare
                    && let Some(subtype) = after[end..].strip_prefix('/')
                    && token_length(subtype) > 0
                    && end > 0
                {
                    end += 1 + token_length(subtype);
                    let start = text.len() - after.len();
                    bare.push(start..start + end);
                }
                value.push_str(&after[..end]);
                rest = &after[end..];
                if end == 0 {
                    return None;
                }
            }
            rest = rest.trim_start_matches([' ', '\t']);
            if !rest.is_empty() && !rest.starts_with(';') {
                return None;
            }
            parameters.push((name.to_owned(), value));
        }
        Self::new(essence.to_ascii_lowercase(), parameters)
    }
    fn new(essence: String, mut parameters: Vec<(String, String)>) -> Option<Self> {
        for (name, value) in &mut parameters {
            // RFC 9110 section 5.6.4 allows no control character but a tab.
            if name.is_empty()
                || !name.bytes().all(token)
                || value.chars().any(|c| c.is_ascii_control() && c != '\t')
            {
                return None;
            }
            name.make_ascii_lowercase();
            if name == "charset" {
                value.make_ascii_lowercase();
            }
        }
        parameters.sort_by(|a, b| a.0.cmp(&b.0));
        Some(Self {
            essence,
            parameters,
        })
    }
    /// The same type and subtype with these parameters, spelled as [`Self::parse`] spells
    /// them. `None` when a media type cannot hold one of them.
    pub fn with_parameters<'a>(
        &self,
        parameters: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Option<Self> {
        let parameters = parameters.into_iter();
        Self::new(
            self.essence.clone(),
            parameters.map(|(n, v)| (n.into(), v.into())).collect(),
        )
    }
    /// The type and subtype, without parameters.
    pub fn essence(&self) -> &str {
        &self.essence
    }
    /// The type before the slash.
    pub fn top_level(&self) -> &str {
        self.essence.split_once('/').map_or("", |(ty, _)| ty)
    }
    /// The subtype, with any suffix.
    pub fn subtype(&self) -> &str {
        self.essence.split_once('/').map_or("", |(_, sub)| sub)
    }
    /// Every parameter by name, a repeated name's in the order written.
    pub fn parameters(&self) -> impl Iterator<Item = (&str, &str)> {
        self.parameters.iter().map(|(n, v)| (&**n, &**v))
    }
    /// The first value of the parameter with this lowercase name.
    pub fn parameter(&self, name: &str) -> Option<&str> {
        let at = self.parameters.partition_point(|(n, _)| &**n < name);
        let (found, value) = self.parameters.get(at)?;
        (found == name).then_some(value)
    }
    /// Whether a parameter name occurs more than once.
    pub fn repeats_a_parameter(&self) -> bool {
        self.parameters
            .windows(2)
            .any(|pair| pair[0].0 == pair[1].0)
    }
    /// Whether content of this type is JSON: `application/json`, `text/json`, or, under any
    /// top-level type, a subtype with the `+json` suffix (RFC 6839 section 3.1).
    pub fn is_json(&self) -> bool {
        matches!(&*self.essence, "application/json" | "text/json")
            || self.essence.ends_with("+json")
    }
    /// Whether content of this type is text other than JSON: any `text/*` type, and any type
    /// with a `charset`, which says how characters are encoded.
    pub(crate) fn is_text(&self) -> bool {
        !self.is_json()
            && (self.essence.starts_with("text/") || self.parameter("charset").is_some())
    }
}
impl fmt::Display for MediaType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.essence)?;
        for (name, value) in &self.parameters {
            if !value.is_empty() && value.bytes().all(token) {
                write!(f, "; {name}={value}")?;
            } else {
                let value = value.replace('\\', "\\\\").replace('"', "\\\"");
                write!(f, "; {name}=\"{value}\"")?;
            }
        }
        Ok(())
    }
}
/// A media type this client can send or match: no parameter name is repeated, and `*` is
/// nowhere but, when `ranges` are allowed, in `*/*`, `type/*` and `type/*+suffix`.
pub(crate) fn parse_media(s: &str, ranges: bool) -> Result<MediaType, Diagnostic> {
    usable(MediaType::parse(s.trim_matches([' ', '\t'])), ranges)
}
impl crate::inspect::Edition {
    /// As [`parse_media`], a `content` key of this edition, or a type chosen from such keys.
    pub(crate) fn parse_key(self, s: &str, ranges: bool) -> Result<MediaType, Diagnostic> {
        if self != Self::OpenApi32 {
            return parse_media(s, ranges);
        }
        usable(MediaType::parse_key(s.trim_matches([' ', '\t'])), ranges)
    }
}
impl crate::Operation {
    /// [`parse_key`](crate::inspect::Edition::parse_key) in the edition of this operation.
    pub(crate) fn parse_key(&self, s: &str, ranges: bool) -> Result<MediaType, Diagnostic> {
        match self.store.edition {
            Ok(edition) => edition.parse_key(s, ranges),
            Err(_) => parse_media(s, ranges),
        }
    }
}
fn usable(media: Option<MediaType>, ranges: bool) -> Result<MediaType, Diagnostic> {
    media
        .filter(|media| {
            let (ty, sub) = (media.top_level(), media.subtype());
            let range = media.essence == "*/*"
                || !ty.contains('*')
                    && sub.strip_prefix('*').is_some_and(|suffix| {
                        suffix.is_empty()
                            || suffix.starts_with('+') && suffix.len() > 1 && !suffix.contains('*')
                    });
            !media.repeats_a_parameter() && (!media.essence.contains('*') || ranges && range)
        })
        .ok_or_else(|| Diagnostic::new(Code::InvalidMedia))
}
/// How specifically a key names a selected type, whatever its parameters.
pub(crate) fn specificity(key: &MediaType, selected: &MediaType) -> Option<u8> {
    let sub = key.subtype();
    Some(match sub.strip_prefix('*') {
        Some(_) if key.essence == "*/*" => 0,
        _ if key.top_level() != selected.top_level() => return None,
        Some("") => 1,
        _ if sub == selected.subtype() => 3,
        Some(suffix) if selected.subtype().ends_with(suffix) => 2,
        _ => return None,
    })
}
pub(crate) fn media_matches(key: &MediaType, selected: &MediaType) -> Option<(u8, usize)> {
    key.parameters()
        .all(|(name, value)| selected.parameter(name) == Some(value))
        .then_some((specificity(key, selected)?, key.parameters.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_may_hold_a_media_type_without_quotes() {
        for (key, read) in [
            (
                "multipart/related; type=text/html;a=b",
                Some("multipart/related; a=b; type=\"text/html\""),
            ),
            (
                "multipart/related; type=\"text/html\"",
                Some("multipart/related; type=\"text/html\""),
            ),
            ("a/b; c=d", Some("a/b; c=d")),
            ("a/b; c=d/", None),
            ("a/b; c=/d", None),
            ("a/b; c=d/e/f", None),
        ] {
            let media = MediaType::parse_key(key);
            assert_eq!(media.map(|m| m.to_string()).as_deref(), read, "{key}");
        }
    }
    #[test]
    fn only_the_missing_quotes_are_added_to_a_key() {
        for (key, quoted) in [
            (
                "Multipart/Related ;Type=Text/HTML;a=b; é=\"x/y\" ;c=d/e ",
                "Multipart/Related ;Type=Text/HTML;a=b; é=\"x/y\" ;c=d/e ",
            ),
            (
                "Multipart/Related ;Type=Text/HTML;a=b; f=\"é/y\" ;c=d/e ",
                "Multipart/Related ;Type=\"Text/HTML\";a=b; f=\"é/y\" ;c=\"d/e\" ",
            ),
            ("a/b; c=d", "a/b; c=d"),
            ("a/b; c=d/e/f", "a/b; c=d/e/f"),
            ("json", "json"),
        ] {
            assert_eq!(MediaType::with_quotes(key), quoted);
        }
    }
    #[test]
    fn media_types_parse_as_one_type_with_parameters() {
        for (value, read) in [
            ("application/json", Some("application/json")),
            (
                "Text/Plain;Charset=UTF-8",
                Some("text/plain; charset=utf-8"),
            ),
            (
                "text/plain ; charset=\"u\\tf-8\"",
                Some("text/plain; charset=utf-8"),
            ),
            (
                "a/b;z=\"\u{e9} \\\"\\\\\";Y=V",
                Some("a/b; y=V; z=\"\u{e9} \\\"\\\\\""),
            ),
            ("a/b; p=\"\"", Some("a/b; p=\"\"")),
            ("text/plain;", Some("text/plain")),
            ("text/plain; ;a=b \t", Some("text/plain; a=b")),
            (
                "text/plain; charset=b; charset=a",
                Some("text/plain; charset=b; charset=a"),
            ),
            ("multipart/related; type=text/html", None),
            ("*/*", Some("*/*")),
            ("*/json", Some("*/json")),
            ("text/plain, application/json", None),
            ("text/plain; charset", None),
            ("text/plain; charset=", None),
            ("text/plain; charset=\"open", None),
            ("text/plain; a=\"line\n\"", None),
            ("text /plain", None),
            (" text/plain", None),
            ("text/", None),
            ("/plain", None),
            ("text", None),
            ("", None),
            ("text/plain; a=b c", None),
            ("text/plain\r\n", None),
        ] {
            let media = MediaType::parse(value);
            assert_eq!(media.map(|m| m.to_string()).as_deref(), read, "{value}");
        }
        let media = MediaType::parse("text/plain; charset=b; charset=a; a=c").unwrap();
        assert!(media.repeats_a_parameter());
        assert_eq!(media.parameter("charset"), Some("b"));
        assert_eq!(media.parameter("b"), None);
    }

    #[test]
    fn supplied_parameters_are_read_as_the_parser_reads_them() {
        let plain = MediaType::parse("text/plain; a=b").unwrap();
        let with = |parameters: &[(&str, &str)]| plain.with_parameters(parameters.iter().copied());
        let media = with(&[("Z", "a \"b\""), ("charset", "UTF-8")]).unwrap();
        assert_eq!(
            media.to_string(),
            r#"text/plain; charset=utf-8; z="a \"b\"""#
        );
        assert_eq!(MediaType::parse(&media.to_string()), Some(media));
        assert_eq!(with(&[]).unwrap().to_string(), "text/plain");
        for parameter in [("a b", "c"), ("", "c"), ("a;b", "c"), ("a", "line\n")] {
            assert_eq!(with(&[parameter]), None, "{parameter:?}");
        }
    }

    #[test]
    fn suffix_ranges_rank_between_exact_subtypes_and_wildcards() {
        let selected = parse_media("application/vnd.example+json; profile=example", false).unwrap();
        let ranks = [
            "*/*; profile=example",
            "application/*; profile=example",
            "Application/*+JSON",
            "application/*+json; profile=example",
            "application/vnd.example+json",
        ]
        .map(|key| media_matches(&parse_media(key, true).unwrap(), &selected).unwrap());
        assert!(ranks.windows(2).all(|pair| pair[0] < pair[1]), "{ranks:?}");
    }

    #[test]
    fn suffix_range_requires_a_concrete_type_and_a_nonempty_suffix() {
        let key = "application/*+xml";
        assert!(parse_media(key, true).is_ok());
        assert!(parse_media(key, false).is_err());
        for key in [
            "*/*+xml",
            "application/*+",
            "application/*+x*l",
            "application/x*+xml",
        ] {
            assert!(parse_media(key, true).is_err(), "{key}");
        }
    }
}

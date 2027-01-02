//! Read OAS runtime expressions from one supplied parent exchange.
//! No transport, base guessing, authority decision or request is involved.
use super::{Interaction, Value, ValueKind};
use crate::diagnostics::Code;
use fluent_uri::UriRef;

/// Fields available to expressions. Supply decoded effective *declared*
/// request parameters only. Never pass a capture of arbitrary request headers.
/// Retain separate values. An ambiguous header cannot resolve a destination.
#[derive(Default)]
pub struct Fields<'a> {
    /// One row per value in the effective parameters of this message.
    pub headers: &'a [(&'a str, &'a str)],
    /// Decoded query parameters by their case-sensitive names.
    pub query: &'a [(&'a str, &'a str)],
    /// Decoded path parameters by their case-sensitive names.
    pub path: &'a [(&'a str, &'a str)],
    /// Actual decoded JSON body. None denotes absence, distinct from null.
    pub body: Option<&'a Value>,
}

/// The message pair of the enclosing use. Leave unavailable facts absent.
#[derive(Default)]
pub struct Exchange<'a> {
    /// URL of the actual request.
    pub url: Option<&'a str>,
    /// HTTP method token.
    pub method: Option<&'a str>,
    /// Actual response status, if available.
    pub status: Option<u16>,
    /// Request body and declared parameter values.
    pub request: Fields<'a>,
    /// Response body and field values.
    pub response: Fields<'a>,
}

/// No error echoes a secret-bearing key or URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetError {
    /// A required exchange fact was absent.
    Missing,
    /// No single value was established.
    Multiple,
    /// Unknown expression or invalid pointer.
    Expression,
    /// A URL cannot be obtained from the selected value.
    Shape,
    /// A reserved character in a substitution would require an encoding choice.
    Encoding,
    /// This reader cannot establish an absolute URI.
    Destination,
    /// A reader or caller resource bound was reached.
    Limit,
}

fn single<'a>(
    rows: &[(&'a str, &'a str)],
    key: &str,
    header: bool,
) -> Result<&'a str, TargetError> {
    let mut values = rows.iter().filter(|(name, _)| {
        if header {
            name.eq_ignore_ascii_case(key)
        } else {
            *name == key
        }
    });
    let (_, value) = values.next().ok_or(TargetError::Missing)?;
    if values.next().is_some() {
        return Err(TargetError::Multiple);
    }
    Ok(value)
}

fn append(
    result: &mut String,
    value: &str,
    embedded: bool,
    limit: usize,
) -> Result<(), TargetError> {
    if value.len() > limit.saturating_sub(result.len()) {
        return Err(TargetError::Limit);
    }
    if embedded
        && !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
    {
        return Err(TargetError::Encoding);
    }
    result.push_str(value);
    Ok(())
}

fn expand(
    result: &mut String,
    key: &str,
    exchange: &Exchange<'_>,
    embedded: bool,
    limit: usize,
) -> Result<(), TargetError> {
    let mut write = |value: &str| append(result, value, embedded, limit);
    match key {
        "$url" => return write(exchange.url.ok_or(TargetError::Missing)?),
        "$method" => return write(exchange.method.ok_or(TargetError::Missing)?),
        "$statusCode" => return write(&exchange.status.ok_or(TargetError::Missing)?.to_string()),
        _ => {}
    }
    let (fields, selector) = if let Some(rest) = key.strip_prefix("$request.") {
        (&exchange.request, rest)
    } else if let Some(rest) = key.strip_prefix("$response.") {
        (&exchange.response, rest)
    } else {
        return Err(TargetError::Expression);
    };
    if let Some(name) = selector.strip_prefix("header.") {
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        {
            return Err(TargetError::Expression);
        }
        return write(single(fields.headers, name, true)?);
    }
    if let Some(name) = selector.strip_prefix("query.") {
        return write(single(fields.query, name, false)?);
    }
    if let Some(name) = selector.strip_prefix("path.") {
        return write(single(fields.path, name, false)?);
    }
    let ptr = match selector {
        "body" => "",
        _ => selector
            .strip_prefix("body#")
            .ok_or(TargetError::Expression)?,
    };
    let value = fields
        .body
        .ok_or(TargetError::Missing)?
        .pointer(ptr)
        .map_err(|err| match err.code() {
            Code::MissingReference => TargetError::Missing,
            Code::Limit => TargetError::Limit,
            _ => TargetError::Expression,
        })?;
    match value.kind() {
        ValueKind::String => write(value.as_str().ok_or(TargetError::Shape)?),
        ValueKind::Boolean | ValueKind::Number if embedded => write(value.raw()),
        _ => Err(TargetError::Shape),
    }
}

impl Interaction<'_> {
    /// Read the exact callback key at this use against its immediate parent.
    /// Returns a candidate URI only. Treat it as sensitive, untrusted data.
    /// A receiver's route and the sender's permission must be checked separately.
    /// This reader currently handles absolute targets and substitutions that
    /// require no choice of component escaping. The byte limit includes literals.
    pub fn target(&self, exchange: &Exchange<'_>, limit: usize) -> Result<String, TargetError> {
        let key = self
            .receiver
            .expression
            .as_deref()
            .ok_or(TargetError::Expression)?;
        let mut target = String::new();
        if key.starts_with('$') {
            expand(&mut target, key, exchange, false, limit)?;
        } else {
            let mut rest = key;
            while let Some((literal, tail)) = rest.split_once('{') {
                append(&mut target, literal, false, limit)?;
                let (expression, suffix) = tail.split_once('}').ok_or(TargetError::Expression)?;
                expand(
                    &mut target,
                    expression,
                    exchange,
                    !literal.is_empty() || !suffix.is_empty() || rest.len() != key.len(),
                    limit,
                )?;
                rest = suffix;
            }
            append(&mut target, rest, false, limit)?;
        }
        if !UriRef::parse(target.as_str()).is_ok_and(|uri| uri.scheme().is_some()) {
            return Err(TargetError::Destination);
        }
        Ok(target)
    }
}

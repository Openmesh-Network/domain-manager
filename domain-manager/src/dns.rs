//! DNS naming and legacy zone-file helpers shared by the API and importer.

use crate::error::{AppError, AppResult};

const DEFAULT_TTL: i64 = 3600;

#[derive(Clone, Debug)]
pub struct ZoneRecord {
    pub name: String,
    pub record_type: String,
    pub content: String,
    pub ttl: i64,
    pub prio: i32,
}

#[derive(Clone, Debug)]
pub struct ZoneImport {
    pub subdomain: String,
    /// Present only for one-level subdomains, where the `user` TXT record
    /// becomes an ownership row. Nested scopes inherit their parent's owner.
    pub owner: Option<String>,
    pub records: Vec<ZoneRecord>,
}

pub fn normalize_domain(value: &str) -> AppResult<String> {
    let domain = value.trim().trim_end_matches('.').to_ascii_lowercase();
    validate_labels(&domain, false)?;
    if domain.is_empty() {
        return Err(AppError::BadRequest("Domain must not be empty".into()));
    }
    Ok(domain)
}

pub fn managed_zone(domain: &str, domains: &[String]) -> AppResult<String> {
    let zone = normalize_domain(domain)?;
    if domains.iter().any(|candidate| candidate == &zone) {
        Ok(zone)
    } else {
        Err(AppError::NotFound(format!(
            "Domain {zone} is not managed by this service"
        )))
    }
}

pub fn canonical_subdomain(subdomain: &str, domain: &str) -> AppResult<String> {
    let domain = normalize_domain(domain)?;
    let value = subdomain.trim().trim_end_matches('.').to_ascii_lowercase();
    validate_labels(&value, false)?;

    if value == domain {
        return Err(AppError::BadRequest(
            "The base domain cannot be managed as a subdomain".into(),
        ));
    }

    let suffix = format!(".{domain}");
    let label = value.strip_suffix(&suffix).unwrap_or(value.as_str());
    if label.is_empty() || label.contains('.') {
        return Err(AppError::BadRequest(
            "Only one-level subdomains under the base domain are managed".into(),
        ));
    }

    validate_labels(label, false)?;
    Ok(format!("{label}.{domain}"))
}

pub fn validate_record_type(value: &str) -> AppResult<String> {
    let record_type = value.trim().to_ascii_uppercase();
    if record_type == "SOA" {
        return Err(AppError::BadRequest("SOA records are not allowed".into()));
    }
    if record_type.is_empty()
        || record_type.len() > 10
        || !record_type
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(AppError::BadRequest(format!(
            "Invalid DNS record type: {value}"
        )));
    }
    Ok(record_type)
}

pub fn record_name(value: &str, subdomain_fqdn: &str) -> AppResult<String> {
    let value = value.trim().trim_end_matches('.').to_ascii_lowercase();

    let name = match value.as_str() {
        "" | "@" => subdomain_fqdn.to_ascii_lowercase(),
        "*" => format!("*.{subdomain_fqdn}"),
        _ => {
            let (wildcard, candidate) = match value.strip_prefix("*.") {
                Some(rest) if !rest.is_empty() => (true, rest),
                None => (false, value.as_str()),
                _ => {
                    return Err(AppError::BadRequest("Invalid wildcard record name".into()));
                }
            };

            let base = if candidate.eq_ignore_ascii_case(subdomain_fqdn)
                || candidate
                    .to_ascii_lowercase()
                    .ends_with(&format!(".{subdomain_fqdn}"))
            {
                candidate.to_ascii_lowercase()
            } else {
                format!("{candidate}.{subdomain_fqdn}")
            };

            if wildcard { format!("*.{base}") } else { base }
        }
    };

    validate_labels(&name, true)?;
    if !in_scope(&name, subdomain_fqdn) {
        return Err(AppError::BadRequest(format!(
            "Record name {name} is outside {subdomain_fqdn}"
        )));
    }
    Ok(name)
}

pub fn in_scope(name: &str, subdomain_fqdn: &str) -> bool {
    name.eq_ignore_ascii_case(subdomain_fqdn)
        || name
            .strip_suffix(subdomain_fqdn)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

pub fn parse_zone_file(
    file_name: &str,
    domain: &str,
    contents: &str,
) -> AppResult<Option<ZoneImport>> {
    let domain = normalize_domain(domain)?;
    let suffix = format!(".{domain}");
    let raw_subdomain = file_name
        .strip_prefix("db.")
        .and_then(|value| value.strip_suffix(&suffix))
        .ok_or_else(|| {
            AppError::BadRequest(format!(
                "Zone file {file_name} does not match db.<subdomain>.{domain}"
            ))
        })?;
    let value = raw_subdomain
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    validate_labels(&value, false)?;
    if value.is_empty() {
        return Err(AppError::BadRequest(format!(
            "Zone file {file_name} does not name a subdomain"
        )));
    }

    // Only one-level subdomains can be owned. Deeper names belong to the
    // owner of their one-level subdomain, but their records still exist.
    let owns_subdomain = !value.contains('.');
    let subdomain = format!("{value}.{domain}");
    let owner_name = format!("user.{subdomain}");

    let mut owner = None;
    let mut records = Vec::new();

    for line in contents.lines() {
        let line = strip_comment(line).trim().to_string();
        if line.is_empty() || line.starts_with('$') {
            continue;
        }

        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 3 {
            continue;
        }

        let raw_name = parts[0];
        let mut index = 1;
        let ttl = parts
            .get(index)
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(DEFAULT_TTL);
        if parts[index].parse::<i64>().is_ok() {
            index += 1;
        }
        if parts
            .get(index)
            .is_some_and(|value| value.eq_ignore_ascii_case("in"))
        {
            index += 1;
        }
        let Some(raw_type) = parts.get(index) else {
            continue;
        };
        if raw_type.eq_ignore_ascii_case("SOA") {
            continue;
        }
        let record_type = validate_record_type(raw_type)?;
        index += 1;
        let content = parts.get(index..).unwrap_or_default().join(" ");
        if content.is_empty() {
            continue;
        }

        let name = record_name(raw_name, &subdomain)?;
        if record_type == "TXT" && name.eq_ignore_ascii_case(&owner_name) {
            // The marker is metadata, not a DNS record. It only creates
            // ownership for a one-level subdomain.
            if !owns_subdomain {
                continue;
            }
            let value = unquote(&content);
            if let Some(existing) = &owner
                && existing != &value
            {
                return Err(AppError::Conflict(format!(
                    "Conflicting owners in {file_name}: {existing} and {value}"
                )));
            }
            owner = Some(value);
            continue;
        }

        let prio = if record_type == "MX" {
            content
                .split_whitespace()
                .next()
                .and_then(|value| value.parse::<i32>().ok())
                .unwrap_or(0)
        } else {
            0
        };

        records.push(ZoneRecord {
            name,
            record_type,
            content,
            ttl,
            prio,
        });
    }

    if owns_subdomain {
        let Some(owner) = owner else {
            log::warn!("Skipping {file_name}: no user TXT ownership record found");
            return Ok(None);
        };

        return Ok(Some(ZoneImport {
            subdomain,
            owner: Some(owner),
            records,
        }));
    }

    Ok(Some(ZoneImport {
        subdomain,
        owner: None,
        records,
    }))
}

fn validate_labels(name: &str, allow_service_labels: bool) -> AppResult<()> {
    if name.is_empty() {
        return Err(AppError::BadRequest("DNS name must not be empty".into()));
    }

    for (position, label) in name.split('.').enumerate() {
        if label.is_empty() || label.len() > 63 {
            return Err(AppError::BadRequest(format!(
                "Invalid DNS label: {label:?}"
            )));
        }
        if label == "*" {
            if !allow_service_labels || position != 0 {
                return Err(AppError::BadRequest(
                    "Wildcards are only allowed as the first label".into(),
                ));
            }
            continue;
        }

        let bytes = label.as_bytes();
        let valid = bytes.iter().all(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || *byte == b'-'
                || (allow_service_labels && *byte == b'_')
        });
        let valid_edges = bytes.first().is_some_and(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || (allow_service_labels && *byte == b'_')
        }) && bytes.last().is_some_and(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || (allow_service_labels && *byte == b'_')
        });
        if !valid || !valid_edges {
            return Err(AppError::BadRequest(format!(
                "Invalid DNS label: {label:?}"
            )));
        }
    }

    Ok(())
}

fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    for (index, character) in line.char_indices() {
        match character {
            '"' => quoted = !quoted,
            ';' if !quoted => return &line[..index],
            _ => {}
        }
    }
    line
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    let value = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(value);
    value.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_zone_accepts_only_configured_domains() {
        let domains = vec!["example.com".to_string(), "example.org".to_string()];
        assert_eq!(
            managed_zone("Example.COM.", &domains).unwrap(),
            "example.com"
        );
        assert_eq!(managed_zone("example.org", &domains).unwrap(), "example.org");
        assert!(managed_zone("example.net", &domains).is_err());
        assert!(managed_zone("web.example.com", &domains).is_err());
    }

    #[test]
    fn canonicalizes_one_level_subdomains_under_the_base_domain() {
        assert_eq!(
            canonical_subdomain("web", "Example.COM.").unwrap(),
            "web.example.com"
        );
        assert_eq!(
            canonical_subdomain("web.example.com.", "example.com").unwrap(),
            "web.example.com"
        );
        assert!(canonical_subdomain("api.web.example.com", "example.com").is_err());
        assert!(canonical_subdomain("api.web", "example.com").is_err());
        assert!(canonical_subdomain("bad_label", "example.com").is_err());
        assert!(canonical_subdomain("example.com", "example.com").is_err());
    }

    #[test]
    fn record_names_stay_inside_the_subdomain() {
        let scope = "web.example.com";
        assert_eq!(record_name("@", scope).unwrap(), scope);
        assert_eq!(record_name("www", scope).unwrap(), "www.web.example.com");
        assert_eq!(record_name("*", scope).unwrap(), "*.web.example.com");
        assert_eq!(
            record_name("api.web.example.com.", scope).unwrap(),
            "api.web.example.com"
        );
        assert_eq!(
            record_name("*.api", scope).unwrap(),
            "*.api.web.example.com"
        );
        assert_eq!(
            record_name("_sip._tcp", scope).unwrap(),
            "_sip._tcp.web.example.com"
        );
    }

    #[test]
    fn soa_records_are_rejected() {
        assert_eq!(validate_record_type("a").unwrap(), "A");
        assert_eq!(validate_record_type("TYPE65535").unwrap(), "TYPE65535");
        assert!(validate_record_type("SOA").is_err());
        assert!(validate_record_type("INVALID TYPE").is_err());
    }

    #[test]
    fn imports_legacy_owner_and_records_without_soa() {
        let zone = r#"
$ORIGIN web.example.com.
@ 3600 IN SOA ns.example.com. hostmaster.example.com. 1 3600 600 1209600 3600
user 3600 IN TXT ethereum:abc
@ 3600 IN A 192.0.2.10
* 3600 IN A 192.0.2.10
www 600 IN AAAA 2001:db8::1
"#;
        let import = parse_zone_file("db.web.example.com", "example.com", zone)
            .unwrap()
            .unwrap();

        assert_eq!(import.subdomain, "web.example.com");
        assert_eq!(import.owner.as_deref(), Some("ethereum:abc"));
        assert_eq!(import.records.len(), 3);
        assert_eq!(import.records[0].name, "web.example.com");
        assert_eq!(import.records[0].record_type, "A");
        assert_eq!(import.records[1].name, "*.web.example.com");
        assert_eq!(import.records[2].name, "www.web.example.com");
        assert_eq!(import.records[2].ttl, 600);
    }

    #[test]
    fn imports_nested_zone_records_without_creating_ownership() {
        let zone = r#"
$ORIGIN api.web.example.com.
@ 3600 IN SOA ns.example.com. hostmaster.example.com. 1 3600 600 1209600 3600
user 3600 IN TXT ethereum:abc
@ 3600 IN A 192.0.2.11
* 3600 IN AAAA 2001:db8::2
"#;
        let import = parse_zone_file("db.api.web.example.com", "example.com", zone)
            .unwrap()
            .unwrap();

        assert_eq!(import.subdomain, "api.web.example.com");
        assert!(import.owner.is_none());
        assert_eq!(import.records.len(), 2);
        assert_eq!(import.records[0].name, "api.web.example.com");
        assert_eq!(import.records[0].record_type, "A");
        assert_eq!(import.records[1].name, "*.api.web.example.com");
        assert_eq!(import.records[1].record_type, "AAAA");
    }

    #[test]
    fn imports_an_empty_owner_marker() {
        let zone = r#"
@ 3600 IN A 192.0.2.13
user 3600 IN TXT ""
"#;
        let import = parse_zone_file("db.web.example.com", "example.com", zone)
            .unwrap()
            .unwrap();

        assert_eq!(import.subdomain, "web.example.com");
        assert_eq!(import.owner.as_deref(), Some(""));
        assert_eq!(import.records.len(), 1);
        assert_eq!(import.records[0].name, "web.example.com");
    }

    #[test]
    fn nested_zone_files_do_not_require_a_user_marker() {
        let zone = r#"
@ 3600 IN A 192.0.2.12
"#;
        let import = parse_zone_file("db.api.web.example.com", "example.com", zone)
            .unwrap()
            .unwrap();

        assert_eq!(import.subdomain, "api.web.example.com");
        assert!(import.owner.is_none());
        assert_eq!(import.records.len(), 1);
        assert_eq!(import.records[0].name, "api.web.example.com");
    }
}

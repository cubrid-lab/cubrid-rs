//! DSN (Data Source Name) parser for CUBRID connection strings.
//!
//! # Format
//!
//! ```text
//! cubrid://[user[:password]]@host[:port]/database[?autocommit=true&timeout=30]
//! ```

use std::fmt;
use std::time::Duration;

/// Parsed DSN (Data Source Name) for a CUBRID connection.
#[derive(Clone)]
pub struct Dsn {
    /// Database host.
    pub host: String,
    /// Broker port (default: 33000).
    pub port: u16,
    /// Database name.
    pub database: String,
    /// Database user (default: "").
    pub user: String,
    /// Database password (default: "").
    pub password: String,
    /// Auto-commit mode (default: true).
    pub auto_commit: bool,
    /// Deadline (default: 30s; zero means unbounded). It bounds connect plus
    /// handshake as a whole, and each later request/response exchange: execute,
    /// each fetch, commit, rollback and cleanup. A query that fetches several
    /// batches may take longer in total. Expiry is reported as an I/O error of
    /// kind `TimedOut`; the session is then retired and nothing is replayed.
    /// Raise it for statements that legitimately run longer.
    pub timeout: Duration,
    /// Require TLS (`ssl=true`; default: false). The broker must run with
    /// `SSL=ON` and the crate must be built with the `tls` feature. There is no
    /// fallback to plain TCP and no way to skip certificate verification.
    pub ssl: bool,
    /// PEM file of the CA certificates to trust (`ssl_ca=/path/ca.pem`). When
    /// unset, the public Web PKI roots are trusted.
    pub ssl_ca: Option<String>,
}

// Written by hand so that logging a DSN never logs its password.
impl fmt::Debug for Dsn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let password = if self.password.is_empty() { "" } else { "***" };
        f.debug_struct("Dsn")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("user", &self.user)
            .field("password", &password)
            .field("auto_commit", &self.auto_commit)
            .field("timeout", &self.timeout)
            .field("ssl", &self.ssl)
            .field("ssl_ca", &self.ssl_ca)
            .finish()
    }
}

impl Default for Dsn {
    fn default() -> Self {
        Self {
            host: "localhost".to_string(),
            port: 33000,
            database: String::new(),
            user: String::new(),
            password: String::new(),
            auto_commit: true,
            timeout: Duration::from_secs(30),
            ssl: false,
            ssl_ca: None,
        }
    }
}

impl Dsn {
    /// Parse a CUBRID DSN string.
    ///
    /// Unknown query options and unrecognised values are errors, so that a typo
    /// cannot silently change behaviour. Boolean options accept `true`, `1`,
    /// `yes`, `false`, `0` and `no`. Errors never repeat credentials.
    ///
    /// # Format
    ///
    /// ```text
    /// cubrid://[user[:password]]@host[:port]/database[?autocommit=true&timeout=30]
    /// ```
    ///
    /// # Examples
    ///
    /// ```
    /// use cubrid_client::Dsn;
    ///
    /// let dsn = Dsn::parse("cubrid://dba:@localhost:33000/demodb").unwrap();
    /// assert_eq!(dsn.host, "localhost");
    /// assert_eq!(dsn.port, 33000);
    /// assert_eq!(dsn.database, "demodb");
    /// assert_eq!(dsn.user, "dba");
    /// assert_eq!(dsn.password, "");
    /// assert!(dsn.auto_commit);
    /// ```
    pub fn parse(dsn: &str) -> Result<Self, String> {
        // Validate scheme
        let rest = dsn
            .strip_prefix("cubrid://")
            .ok_or_else(|| "DSN must start with 'cubrid://'".to_string())?;

        let mut result = Dsn::default();

        // Split at '?' to separate query params
        let (main_part, query_part) = match rest.find('?') {
            Some(pos) => (&rest[..pos], Some(&rest[pos + 1..])),
            None => (rest, None),
        };

        // Split user_info@host_and_db
        let (user_part, host_and_db) = match main_part.rfind('@') {
            Some(pos) => (Some(&main_part[..pos]), &main_part[pos + 1..]),
            None => (None, main_part),
        };

        // Parse user:password
        if let Some(user_info) = user_part {
            match user_info.find(':') {
                Some(pos) => {
                    result.user = percent_decode(&user_info[..pos], "user")?;
                    result.password = percent_decode(&user_info[pos + 1..], "password")?;
                }
                None => {
                    result.user = percent_decode(user_info, "user")?;
                }
            }
        }

        // Parse host[:port]/database
        let (host_port, db) = match host_and_db.find('/') {
            Some(pos) => (&host_and_db[..pos], &host_and_db[pos + 1..]),
            None => return Err("database name is required in DSN".to_string()),
        };

        if db.is_empty() {
            return Err("database name is required in DSN".to_string());
        }
        result.database = db.to_string();

        // Parse host[:port]
        // Handle IPv6 addresses [::1]:port
        if host_port.starts_with('[') {
            // IPv6
            match host_port.find(']') {
                Some(end) => {
                    result.host = host_port[1..end].to_string();
                    if end + 1 < host_port.len() && host_port.as_bytes()[end + 1] == b':' {
                        result.port = parse_port(&host_port[end + 2..])?;
                    }
                }
                None => return Err("invalid IPv6 address in DSN".to_string()),
            }
        } else {
            match host_port.rfind(':') {
                Some(pos) => {
                    let host = &host_port[..pos];
                    if !host.is_empty() {
                        result.host = host.to_string();
                    }
                    result.port = parse_port(&host_port[pos + 1..])?;
                }
                None => {
                    if !host_port.is_empty() {
                        result.host = host_port.to_string();
                    }
                }
            }
        }

        // Parse query parameters
        if let Some(qs) = query_part {
            // With no credentials before the '?', an '@' after it means an
            // unencoded '?' or '/' in the password moved it into the query.
            if user_part.is_none() && qs.contains('@') {
                return Err(CREDENTIALS_IN_QUERY.to_string());
            }
            for param in qs.split('&').filter(|param| !param.is_empty()) {
                let (key, val) = param.split_once('=').unwrap_or((param, ""));
                match key {
                    "autocommit" => result.auto_commit = parse_bool(key, val)?,
                    "timeout" => {
                        result.timeout = Duration::from_secs(
                            val.parse::<u64>()
                                .map_err(|e| format!("invalid timeout: {e}"))?,
                        );
                    }
                    // A typo must not silently mean plain text.
                    "ssl" => result.ssl = parse_bool(key, val)?,
                    "ssl_ca" => {
                        result.ssl_ca = Some(percent_decode(val, "ssl_ca")?);
                    }
                    // The "option name" may be part of a password.
                    _ if param.contains('@') => return Err(CREDENTIALS_IN_QUERY.to_string()),
                    _ => return Err(format!("unknown DSN option: {key}")),
                }
            }
        }

        if result.ssl_ca.is_some() && !result.ssl {
            return Err("ssl_ca requires ssl=true".to_string());
        }
        Ok(result)
    }
}

/// Read an explicit broker port. Port 0 is not a port a client can dial
/// (it asks an operating system to pick one when binding), so a DSN naming
/// it is a configuration error rather than a connection to try later.
fn parse_port(text: &str) -> Result<u16, String> {
    match text.parse::<u16>() {
        Ok(0) => Err("invalid port: port must be between 1 and 65535".to_string()),
        Ok(port) => Ok(port),
        Err(e) => Err(format!("invalid port: {e}")),
    }
}

const CREDENTIALS_IN_QUERY: &str = "invalid DSN query: percent-encode '?', '/' and '@' in \
    credentials, and '@' as %40 in ssl_ca when there are no credentials";

/// Read a boolean option. The error names the option, never its value.
fn parse_bool(option: &str, value: &str) -> Result<bool, String> {
    match value {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        _ => Err(format!(
            "invalid {option} value in DSN: use true, false, 1, 0, yes or no"
        )),
    }
}

/// Percent-decode one DSN component (handles %XX sequences).
///
/// Decoded bytes are collected first and then read as UTF-8, because a
/// percent-encoded non-ASCII character spans several bytes. Pushing each byte
/// as a `char` would read it as Latin-1 and change the text. The error names
/// only the field, never its value, since the component may be a password.
fn percent_decode(s: &str, field: &str) -> Result<String, String> {
    let bytes = s.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                decoded.push(byte);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(decoded).map_err(|_| format!("invalid {field} in DSN: not valid UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_basic() {
        let dsn = Dsn::parse("cubrid://dba:@localhost:33000/demodb").unwrap();
        assert_eq!(dsn.host, "localhost");
        assert_eq!(dsn.port, 33000);
        assert_eq!(dsn.database, "demodb");
        assert_eq!(dsn.user, "dba");
        assert_eq!(dsn.password, "");
        assert!(dsn.auto_commit);
        assert_eq!(dsn.timeout, Duration::from_secs(30));
    }

    #[test]
    fn test_parse_with_password() {
        let dsn = Dsn::parse("cubrid://admin:secret@db.example.com:33000/production").unwrap();
        assert_eq!(dsn.host, "db.example.com");
        assert_eq!(dsn.user, "admin");
        assert_eq!(dsn.password, "secret");
        assert_eq!(dsn.database, "production");
    }

    #[test]
    fn test_parse_no_password() {
        let dsn = Dsn::parse("cubrid://dba@localhost/testdb").unwrap();
        assert_eq!(dsn.user, "dba");
        assert_eq!(dsn.password, "");
        assert_eq!(dsn.port, 33000); // default
        assert_eq!(dsn.database, "testdb");
    }

    #[test]
    fn test_parse_no_user() {
        let dsn = Dsn::parse("cubrid://localhost:33000/testdb").unwrap();
        assert_eq!(dsn.host, "localhost");
        assert_eq!(dsn.port, 33000);
        assert_eq!(dsn.user, "");
        assert_eq!(dsn.database, "testdb");
    }

    #[test]
    fn test_parse_autocommit_false() {
        let dsn = Dsn::parse("cubrid://dba:@localhost:33000/demodb?autocommit=false").unwrap();
        assert!(!dsn.auto_commit);
    }

    #[test]
    fn test_parse_timeout() {
        let dsn = Dsn::parse("cubrid://dba:@localhost:33000/demodb?timeout=60").unwrap();
        assert_eq!(dsn.timeout, Duration::from_secs(60));
    }

    #[test]
    fn test_parse_multiple_params() {
        let dsn = Dsn::parse("cubrid://dba:@localhost:33000/demodb?autocommit=false&timeout=120")
            .unwrap();
        assert!(!dsn.auto_commit);
        assert_eq!(dsn.timeout, Duration::from_secs(120));
    }

    #[test]
    fn test_parse_invalid_scheme() {
        let result = Dsn::parse("mysql://localhost/testdb");
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("cubrid://"));
    }

    #[test]
    fn test_parse_missing_database() {
        let result = Dsn::parse("cubrid://localhost:33000/");
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("database"));
    }

    #[test]
    fn test_parse_no_slash() {
        let result = Dsn::parse("cubrid://localhost:33000");
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_percent_encoded_password() {
        let dsn = Dsn::parse("cubrid://user:p%40ss@localhost/db").unwrap();
        assert_eq!(dsn.user, "user");
        assert_eq!(dsn.password, "p@ss");
    }

    // A percent-encoded non-ASCII credential is the UTF-8 bytes of the text,
    // so the decoded bytes must be read as UTF-8, not one Latin-1 char per byte.
    #[test]
    fn test_parse_percent_encoded_utf8_credentials() {
        let dsn =
            Dsn::parse("cubrid://%EC%82%AC%EC%9A%A9%EC%9E%90:%EC%95%94%ED%98%B8@localhost/db")
                .unwrap();
        assert_eq!(dsn.user, "사용자");
        assert_eq!(dsn.password, "암호");
    }

    // A non-ASCII credential typed directly in the DSN must be kept as written.
    #[test]
    fn test_parse_raw_utf8_credentials() {
        let dsn = Dsn::parse("cubrid://사용자:pässwörd@localhost/db").unwrap();
        assert_eq!(dsn.user, "사용자");
        assert_eq!(dsn.password, "pässwörd");
    }

    // Bytes that are not valid UTF-8 cannot be a credential string. Parsing
    // fails instead of guessing, and the error does not repeat the credential.
    #[test]
    fn test_parse_invalid_utf8_credential_is_rejected_without_echo() {
        let err = Dsn::parse("cubrid://dba:secret%FF@localhost/db").unwrap_err();
        assert!(!err.contains("secret"), "error leaked the password: {err}");
        assert!(!err.contains("%FF"), "error leaked the password: {err}");
    }

    #[test]
    fn test_parse_custom_port() {
        let dsn = Dsn::parse("cubrid://dba@localhost:44000/mydb").unwrap();
        assert_eq!(dsn.port, 44000);
    }

    #[test]
    fn test_parse_default_host() {
        let dsn = Dsn::parse("cubrid://dba@:33000/mydb").unwrap();
        assert_eq!(dsn.host, "localhost");
    }

    #[test]
    fn test_default_values() {
        let dsn = Dsn::default();
        assert_eq!(dsn.host, "localhost");
        assert_eq!(dsn.port, 33000);
        assert!(dsn.database.is_empty());
        assert!(dsn.user.is_empty());
        assert!(dsn.password.is_empty());
        assert!(dsn.auto_commit);
        assert_eq!(dsn.timeout, Duration::from_secs(30));
    }

    #[test]
    fn test_parse_autocommit_yes() {
        let dsn = Dsn::parse("cubrid://dba:@localhost:33000/db?autocommit=yes").unwrap();
        assert!(dsn.auto_commit);
    }

    #[test]
    fn test_parse_autocommit_1() {
        let dsn = Dsn::parse("cubrid://dba:@localhost:33000/db?autocommit=1").unwrap();
        assert!(dsn.auto_commit);
    }

    #[test]
    fn a_misspelled_option_is_named_and_rejected() {
        let err = Dsn::parse("cubrid://dba:@localhost/db?timout=5").unwrap_err();
        assert!(err.contains("timout"), "{err}");
        Dsn::parse("cubrid://dba:@localhost/db?").unwrap();
        Dsn::parse("cubrid://dba:@localhost/db?timeout=5&").unwrap();
    }

    #[test]
    fn an_at_sign_in_the_ca_path_does_not_hide_a_misspelled_option() {
        let err =
            Dsn::parse("cubrid://u:p@h/db?timout=5&ssl=true&ssl_ca=/home/u@x/ca.pem").unwrap_err();
        assert!(err.contains("timout"), "{err}");
        let dsn = Dsn::parse("cubrid://u:p@h/db?ssl=true&ssl_ca=/home/u@x/ca.pem").unwrap();
        assert_eq!(dsn.ssl_ca.as_deref(), Some("/home/u@x/ca.pem"));
    }

    #[test]
    fn autocommit_never_turns_off_by_accident() {
        for value in ["TRUE", "on", "off", "", "2"] {
            let dsn = format!("cubrid://dba:@localhost/db?autocommit={value}");
            let err = Dsn::parse(&dsn).unwrap_err();
            assert!(err.contains("autocommit"), "{err}");
        }
        for (value, expected) in [("no", false), ("0", false), ("yes", true)] {
            let dsn = format!("cubrid://dba:@localhost/db?autocommit={value}");
            assert_eq!(Dsn::parse(&dsn).unwrap().auto_commit, expected);
        }
    }

    #[test]
    fn debug_output_redacts_the_password() {
        let dsn = Dsn::parse("cubrid://u:s3cret@127.0.0.1:33000/db").unwrap();
        let text = format!("{dsn:?}");
        assert!(!text.contains("s3cret"), "{text}");
        assert!(text.contains("***"), "{text}");
    }

    #[test]
    fn no_parse_error_repeats_the_password() {
        for dsn in [
            "cubrdi://u:s3cret@127.0.0.1:33000/db",
            "u:s3cret@127.0.0.1/db",
            "cubrid://u:s3cret@127.0.0.1",
            "cubrid://u:s3cret@127.0.0.1:port/db",
            "cubrid://u:s3cret@127.0.0.1/db?ssl=maybe",
            "cubrid://u:s3cret@127.0.0.1/db?ssl_ca=/x",
            // An unencoded '?' or '/' moves the password into the query part.
            "cubrid://u:1/x?s3cret@127.0.0.1/db",
            "cubrid://u:1/x?s3cret=1@127.0.0.1/db",
            "cubrid://u:1/x?timeout=s3cret@127.0.0.1/db",
            "cubrid://u:1/x?ssl=s3cret@127.0.0.1/db",
            "cubrid://u:1/x?ssl=true&ssl_ca=s3cret@127.0.0.1/db",
        ] {
            let err = Dsn::parse(dsn).unwrap_err();
            assert!(!err.contains("s3cret"), "{dsn} leaked: {err}");
        }
    }

    #[test]
    fn test_clone() {
        let dsn = Dsn::parse("cubrid://dba:secret@localhost:33000/demodb").unwrap();
        let cloned = dsn.clone();
        assert_eq!(cloned.host, "localhost");
        assert_eq!(cloned.user, "dba");
        assert_eq!(cloned.password, "secret");
    }

    #[test]
    fn test_debug() {
        let dsn = Dsn::parse("cubrid://dba:@localhost:33000/demodb").unwrap();
        let debug = format!("{dsn:?}");
        assert!(debug.contains("localhost"));
        assert!(debug.contains("demodb"));
    }

    #[test]
    fn test_percent_decode() {
        assert_eq!(
            percent_decode("hello%20world", "user").unwrap(),
            "hello world"
        );
        assert_eq!(percent_decode("100%25", "user").unwrap(), "100%");
        assert_eq!(
            percent_decode("no_encoding", "user").unwrap(),
            "no_encoding"
        );
        assert_eq!(percent_decode("", "user").unwrap(), "");
        assert_eq!(percent_decode("%EC%95%88", "user").unwrap(), "안");
        assert!(percent_decode("%FF", "user").is_err());
    }

    #[test]
    fn test_parse_ipv6_address() {
        let dsn = Dsn::parse("cubrid://dba:@[::1]:33000/testdb").unwrap();
        assert_eq!(dsn.host, "::1");
        assert_eq!(dsn.port, 33000);
        assert_eq!(dsn.database, "testdb");
    }

    #[test]
    fn test_parse_ipv6_default_port() {
        let dsn = Dsn::parse("cubrid://dba:@[::1]/testdb").unwrap();
        assert_eq!(dsn.host, "::1");
        assert_eq!(dsn.port, 33000);
    }

    #[test]
    fn test_parse_ipv6_invalid_no_closing_bracket() {
        let err = Dsn::parse("cubrid://dba:@[::1/testdb").unwrap_err();
        assert!(err.contains("invalid IPv6"));
    }

    // The smallest and largest real ports parse; 0 and an overflowing value
    // are rejected while parsing, for plain and bracketed hosts alike, so a
    // bad DSN fails before anything tries to dial it.
    #[test]
    fn explicit_port_must_be_between_1_and_65535() {
        for host in ["localhost", "[::1]"] {
            for (port, expected) in [
                ("1", Some(1)),
                ("65535", Some(65535)),
                ("0", None),
                ("65536", None),
            ] {
                let dsn = format!("cubrid://dba:@{host}:{port}/testdb");
                match expected {
                    Some(port) => assert_eq!(Dsn::parse(&dsn).unwrap().port, port, "{dsn}"),
                    None => {
                        let err = Dsn::parse(&dsn).unwrap_err();
                        assert!(err.contains("invalid port"), "{dsn}: {err}");
                    }
                }
            }
        }
    }

    #[test]
    fn test_parse_ipv6_invalid_port() {
        let err = Dsn::parse("cubrid://dba:@[::1]:notaport/testdb").unwrap_err();
        assert!(err.contains("invalid port"));
    }
}

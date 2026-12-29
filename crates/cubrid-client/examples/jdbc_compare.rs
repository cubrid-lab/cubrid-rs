//! Runs `tests/jdbc/cases.txt` with this driver and prints each result in the form that
//! `tests/jdbc/JdbcCompare.java` prints for the CUBRID JDBC driver. See
//! `scripts/jdbc_compare.sh`.
//!
//! `cargo run -p cubrid-client --example jdbc_compare -- <DSN> <cases file>`

use cubrid_client::{Client, Error};
use cubrid_protocol::constants::DataType;
use cubrid_protocol::types::ColumnMetaData;
use cubrid_protocol::value::{CollectionKind, Value};
use cubrid_protocol::ProtocolError;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(dsn), Some(cases)) = (args.next(), args.next()) else {
        return Err("usage: jdbc_compare <DSN> <cases file>".into());
    };
    let mut client = Client::connect(&dsn)?;
    eprintln!("Server: {}", client.ping()?);
    for line in std::fs::read_to_string(cases)?.lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, sql) = line.split_once(": ").ok_or("a case is `name: SQL`")?;
        let result = run(&mut client, sql);
        if name == "setup" {
            result?;
            continue;
        }
        let text = match result {
            Ok(text) => text,
            Err(Error::Protocol(ProtocolError::ServerError { code, .. })) => {
                format!("error {code}")
            }
            Err(other) => format!("unreadable: {other}"),
        };
        println!("{name}: {text}");
    }
    client.close()?;
    Ok(())
}

fn run(client: &mut Client, sql: &str) -> Result<String, Error> {
    let mut statement = client.prepare(sql)?;
    let result = if statement.statement_type().is_select() {
        statement.query_with(client, &[]).map(|result| {
            let mut lines = vec![join(result.columns.iter().map(type_name))];
            lines.extend(result.rows.iter().map(|row| {
                let cells = row.iter().zip(&result.columns);
                join(cells.map(|(value, column)| text(value, column.column_type)))
            }));
            lines.join(" | ")
        })
    } else {
        statement
            .execute(client, &[])
            .map(|count| format!("affected {count}"))
    };
    statement.close(client)?;
    result
}

fn join(items: impl Iterator<Item = String>) -> String {
    items.collect::<Vec<_>>().join(", ")
}

fn type_name(column: &ColumnMetaData) -> String {
    let name = column.column_type.type_name();
    match column.column_type {
        DataType::Numeric => format!("{name}({},{})", column.precision, column.scale),
        _ => name.to_string(),
    }
}

fn text(value: &Value, data_type: DataType) -> String {
    match value {
        // `NUMERIC` is a string in this driver and a `BigDecimal` in JDBC.
        Value::String(v) if data_type == DataType::Numeric => v.clone(),
        Value::Float(v) => format!("bits {:08x}", v.to_bits()),
        Value::Double(v) => format!("bits {:016x}", v.to_bits()),
        Value::Bytes(v) => format!(
            "x{}",
            v.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ),
        Value::String(v) => quoted(v),
        Value::Timestamp { .. } => format!("{value}.000"),
        Value::TimestampTz { zone, .. } => {
            // The value is printed as the wall-clock time and the zone.
            let all = value.to_string();
            format!(
                "{}.000 {zone}",
                all.trim_end_matches(zone.as_str()).trim_end()
            )
        }
        Value::Lob(v) => format!("LOB of {}", v.size),
        Value::Collection(v) => {
            let mut elements: Vec<String> =
                v.elements.iter().map(|e| text(e, v.element_type)).collect();
            if v.kind != CollectionKind::Sequence {
                // The order of the elements has no meaning.
                elements.sort();
            }
            format!("{{{}}}", elements.join(", "))
        }
        other => other.to_string(),
    }
}

fn quoted(text: &str) -> String {
    let mut result = String::from("'");
    for c in text.chars() {
        if c < ' ' {
            result.push_str(&format!("\\x{:02x}", u32::from(c)));
        } else {
            result.push(c);
        }
    }
    result + "'"
}

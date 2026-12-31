//! Request packet builders for CAS function codes.

use crate::codec::PacketWriter;
use crate::constants::*;
use crate::value::{LobKind, Value};

/// Build a PrepareAndExecute request (FC=41).
///
/// This is a combined prepare + execute in one round trip (no bind parameters).
pub fn write_prepare_and_execute(
    sql: &str,
    auto_commit: bool,
    cas_info: &[u8; SIZE_CAS_INFO],
) -> Vec<u8> {
    let mut w = PacketWriter::with_capacity(256);
    w.write_byte(FunctionCode::PrepareAndExecute as u8);
    w.add_int(3); // arg count
    w.write_null_term_string(sql);
    w.add_byte(PREPARE_NORMAL);
    w.add_byte(if auto_commit { 1 } else { 0 });
    w.add_byte(EXECUTE_QUERY_ALL);
    w.add_int(0); // max_col_size
    w.add_int(0); // max_row_size
    w.write_int(0); // NULL bind params (raw — no length prefix)
    w.write_int(SIZE_LONG as i32); // cache time length
    w.write_int(0); // cache_time_sec
    w.write_int(0); // cache_time_usec
    w.add_int(0); // query timeout
    PacketWriter::build_request(w.as_bytes(), cas_info)
}

/// Build a Prepare request (FC=2).
pub fn write_prepare(sql: &str, auto_commit: bool, cas_info: &[u8; SIZE_CAS_INFO]) -> Vec<u8> {
    let mut w = PacketWriter::with_capacity(128);
    w.write_byte(FunctionCode::Prepare as u8);
    w.write_null_term_string(sql);
    w.add_byte(PREPARE_NORMAL);
    w.add_byte(if auto_commit { 1 } else { 0 });
    PacketWriter::build_request(w.as_bytes(), cas_info)
}

/// Build an Execute request (FC=3).
pub fn write_execute(
    query_handle: i32,
    stmt_type: StatementType,
    args: &[Value],
    auto_commit: bool,
    cas_info: &[u8; SIZE_CAS_INFO],
) -> Vec<u8> {
    let fetch_flag: u8 = if stmt_type.is_select() { 1 } else { 0 };

    let mut w = PacketWriter::with_capacity(256);
    w.write_byte(FunctionCode::Execute as u8);
    w.add_int(query_handle);
    w.add_byte(EXECUTE_NORMAL);
    w.add_int(0); // max_col_size
    w.add_int(0); // max_row_size

    // The CAS server reads the fixed arguments first and the bind values last
    // (`fn_execute_internal`, `cas_function.c`): `param_mode` is a separate,
    // empty argument, and each bind value is a (type, value) argument pair.
    w.write_int(0); // param_mode: empty (all parameters are IN)
    w.write_int(1); // fetch_flag argument length (raw)
    w.write_byte(fetch_flag);
    w.add_byte(if auto_commit { 1 } else { 0 });
    w.add_byte(1); // forward_only
    w.add_cache_time();
    w.add_int(0); // query timeout
    w.write_raw_bytes(&encode_bind_params(args));

    PacketWriter::build_request(w.as_bytes(), cas_info)
}

/// Build a Fetch request (FC=8).
pub fn write_fetch(
    query_handle: i32,
    current_tuple_count: i32,
    fetch_size: i32,
    cas_info: &[u8; SIZE_CAS_INFO],
) -> Vec<u8> {
    let mut w = PacketWriter::with_capacity(64);
    w.write_byte(FunctionCode::Fetch as u8);
    w.add_int(query_handle);
    w.add_int(current_tuple_count + 1); // 1-based start position
    w.add_int(fetch_size);
    w.add_byte(0); // case_sensitive
    w.add_int(0); // resultset_index
    PacketWriter::build_request(w.as_bytes(), cas_info)
}

/// Build a CloseReqHandle request (FC=6).
pub fn write_close_req_handle(query_handle: i32, cas_info: &[u8; SIZE_CAS_INFO]) -> Vec<u8> {
    let mut w = PacketWriter::new();
    w.write_byte(FunctionCode::CloseReqHandle as u8);
    w.add_int(query_handle);
    PacketWriter::build_request(w.as_bytes(), cas_info)
}

/// Build a GetLastInsertId request (FC=40).
pub fn write_get_last_insert_id(cas_info: &[u8; SIZE_CAS_INFO]) -> Vec<u8> {
    let mut w = PacketWriter::new();
    w.write_byte(FunctionCode::GetLastInsertId as u8);
    PacketWriter::build_request(w.as_bytes(), cas_info)
}

/// Validate parameters against a prepared statement before anything is sent.
///
/// - The count must equal the statement's placeholder count (`bind_count` from
///   the Prepare response); a wrong number of bind values would make the server
///   misread the request.
/// - An empty byte string is rejected: the server reads a zero-length value
///   argument as NULL, so it would be stored as NULL instead of as an empty value.
/// - A collection must hold plain values of one type, because the wire format has room for
///   one element type only.
pub fn check_bind_params(expected: i32, params: &[Value]) -> Result<(), crate::ProtocolError> {
    if !usize::try_from(expected).is_ok_and(|n| n == params.len()) {
        return Err(crate::ProtocolError::InvalidPacket(format!(
            "statement has {expected} parameter(s) but {} were supplied",
            params.len()
        )));
    }
    for (i, param) in params.iter().enumerate() {
        check_bind_param(param).map_err(|problem| {
            crate::ProtocolError::InvalidPacket(format!("parameter {} {problem}", i + 1))
        })?;
    }
    Ok(())
}

fn check_bind_param(value: &Value) -> Result<(), &'static str> {
    match value {
        Value::Bytes(v) if v.is_empty() => {
            Err("is an empty byte string, which the server would read as NULL")
        }
        Value::Collection(collection) => {
            let mut types = collection
                .elements
                .iter()
                .filter(|v| !v.is_null())
                .map(Value::wire_type);
            if let Some(first) = types.next() {
                if types.any(|t| t != first) {
                    return Err("is a collection with elements of different types");
                }
            }
            for element in &collection.elements {
                if matches!(element, Value::Collection(_)) {
                    return Err("is a collection inside a collection");
                }
                check_bind_param(element)
                    .map_err(|_| "is a collection with an empty byte string")?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Encode bind parameters into wire format.
///
/// Each parameter becomes two request arguments, as the CAS server expects
/// them after the fixed `Execute` arguments:
/// - a type argument `[i32(1)] [u8 type_code]`
/// - a value argument `[i32(len)] [value_bytes]`; NULL is type `Null` with an
///   empty value argument.
///
/// The returned bytes are only the pairs; [`write_execute`] appends them in the
/// correct position.
pub fn encode_bind_params(params: &[Value]) -> Vec<u8> {
    let mut w = PacketWriter::with_capacity(params.len() * 16);
    for param in params {
        encode_one_param(&mut w, param);
    }
    w.into_bytes()
}

fn encode_one_param(w: &mut PacketWriter, value: &Value) {
    w.add_byte(value.wire_type() as u8);
    encode_value(w, value);
}

/// Write `[i32 length][value]`.
fn encode_value(w: &mut PacketWriter, value: &Value) {
    match value {
        Value::Null => {
            w.add_null();
        }
        Value::Bool(v) => {
            w.add_short(i16::from(*v));
        }
        Value::Short(v) => {
            w.add_short(*v);
        }
        Value::Int(v) => {
            w.add_int(*v);
        }
        Value::Long(v) => {
            w.add_long(*v);
        }
        Value::Float(v) => {
            w.add_float(*v);
        }
        Value::Double(v) => {
            w.add_double(*v);
        }
        Value::String(v) => {
            w.write_null_term_string(v); // [len + 1] [bytes] [NUL]
        }
        Value::Bytes(v) => {
            w.add_bytes(v);
        }
        Value::Date { year, month, day } => {
            w.write_int(3 * SIZE_SHORT as i32);
            w.write_short(*year);
            w.write_short(*month);
            w.write_short(*day);
        }
        Value::Time {
            hour,
            minute,
            second,
        } => {
            // The server reads a TIME after skipping a year/month/day prefix
            // (`net_arg_get_time` in `cas_net_buf.c`), so it is sent as six shorts.
            w.write_int(6 * SIZE_SHORT as i32);
            for v in [&0, &0, &0, hour, minute, second] {
                w.write_short(*v);
            }
        }
        Value::Timestamp {
            year,
            month,
            day,
            hour,
            minute,
            second,
        } => {
            w.write_int(6 * SIZE_SHORT as i32);
            for v in [year, month, day, hour, minute, second] {
                w.write_short(*v);
            }
        }
        Value::Datetime {
            year,
            month,
            day,
            hour,
            minute,
            second,
            ms,
        } => {
            w.write_int(SIZE_DATETIME as i32);
            for v in [year, month, day, hour, minute, second, ms] {
                w.write_short(*v);
            }
        }
        zoned @ (Value::TimestampTz { .. } | Value::DatetimeTz { .. }) => {
            w.write_null_term_string(&zoned.to_string());
        }
        Value::Collection(v) => {
            // [u8 element type] then every element as [i32 length][value]. An element's own
            // type wins over `element_type`, which can name a type that is bound as text.
            let element_type = v
                .elements
                .iter()
                .find(|e| !e.is_null())
                .map_or(v.element_type, Value::wire_type);
            let mut inner = PacketWriter::new();
            inner.write_byte(element_type as u8);
            for element in &v.elements {
                encode_value(&mut inner, element);
            }
            w.add_bytes(inner.as_bytes());
        }
        Value::Lob(v) => {
            let mut inner = PacketWriter::new();
            inner.write_int(match v.kind {
                LobKind::Blob => DB_TYPE_BLOB,
                LobKind::Clob => DB_TYPE_CLOB,
            });
            inner.write_long(v.size);
            inner.write_null_term_string(&v.locator);
            w.add_bytes(inner.as_bytes());
        }
        Value::Oid(v) => {
            w.write_int(SIZE_OID as i32);
            w.write_int(v.page);
            w.write_short(v.slot);
            w.write_short(v.volume);
        }
    }
}

/// Database parameter id of the transaction isolation level.
pub const DB_PARAM_ISOLATION_LEVEL: i32 = 1;

/// Build a `GetDbParameter` (FC=4) request.
pub fn write_get_db_parameter(parameter: i32, cas_info: &[u8; SIZE_CAS_INFO]) -> Vec<u8> {
    let mut w = PacketWriter::new();
    w.write_byte(FunctionCode::GetDbParameter as u8);
    w.add_int(parameter);
    PacketWriter::build_request(w.as_bytes(), cas_info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::{Collection, CollectionKind, Lob, Oid};

    #[test]
    fn test_prepare_and_execute_starts_with_header() {
        let cas_info = [0x01, 0x02, 0x03, 0x04];
        let buf = write_prepare_and_execute("SELECT 1", true, &cas_info);
        // First 4 bytes: DATA_LENGTH
        let data_len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        // Next 4 bytes: CAS_INFO
        assert_eq!(&buf[4..8], &cas_info);
        // Payload starts at offset 8
        assert_eq!(buf.len(), 8 + data_len);
        // First byte of payload: function code
        assert_eq!(buf[8], FunctionCode::PrepareAndExecute as u8);
    }

    #[test]
    fn test_prepare_starts_with_header() {
        let cas_info = [0; SIZE_CAS_INFO];
        let buf = write_prepare("SELECT 1", false, &cas_info);
        assert_eq!(buf[8], FunctionCode::Prepare as u8);
    }

    #[test]
    fn test_execute_starts_with_header() {
        let cas_info = [0; SIZE_CAS_INFO];
        let buf = write_execute(1, StatementType::Select, &[], true, &cas_info);
        assert_eq!(buf[8], FunctionCode::Execute as u8);
    }

    #[test]
    fn test_fetch_starts_with_header() {
        let cas_info = [0; SIZE_CAS_INFO];
        let buf = write_fetch(1, 0, 100, &cas_info);
        assert_eq!(buf[8], FunctionCode::Fetch as u8);
    }

    #[test]
    fn test_close_req_handle() {
        let cas_info = [0; SIZE_CAS_INFO];
        let buf = write_close_req_handle(42, &cas_info);
        assert_eq!(buf[8], FunctionCode::CloseReqHandle as u8);
    }

    #[test]
    fn test_get_last_insert_id() {
        let cas_info = [0; SIZE_CAS_INFO];
        let buf = write_get_last_insert_id(&cas_info);
        assert_eq!(buf[8], FunctionCode::GetLastInsertId as u8);
    }

    #[test]
    fn test_encode_bind_params_empty() {
        assert!(encode_bind_params(&[]).is_empty());
    }

    /// Split a request payload (after the 8-byte header and function code) into
    /// its length-prefixed arguments.
    fn split_args(req: &[u8]) -> Vec<Vec<u8>> {
        let mut args = Vec::new();
        let mut pos = 9; // DATA_LENGTH(4) + CAS_INFO(4) + function code(1)
        while pos < req.len() {
            let len = i32::from_be_bytes(req[pos..pos + 4].try_into().unwrap()) as usize;
            args.push(req[pos + 4..pos + 4 + len].to_vec());
            pos += 4 + len;
        }
        assert_eq!(pos, req.len(), "arguments must tile the payload exactly");
        args
    }

    /// The CAS server (`fn_execute_internal` in `cas_function.c`) reads the fixed
    /// arguments first (handle, flag, max_col_size, max_row, param_mode,
    /// fetch_flag, auto_commit, forward_only, cache_time, query_timeout) and only
    /// then the bind values, as `(type, value)` argument pairs.
    #[test]
    fn test_execute_places_bind_pairs_after_the_fixed_arguments() {
        let cas = [0; SIZE_CAS_INFO];
        let none = split_args(&write_execute(7, StatementType::Select, &[], true, &cas));
        assert_eq!(none.len(), 10, "ten fixed arguments and no binds");

        let params = [Value::Int(41), Value::from("x'")];
        let args = split_args(&write_execute(
            7,
            StatementType::Select,
            &params,
            true,
            &cas,
        ));
        assert_eq!(args.len(), 10 + 2 * params.len());
        assert_eq!(
            args[..10],
            none[..10],
            "fixed arguments do not depend on binds"
        );
        assert!(args[4].is_empty(), "param_mode stays empty");
        assert_eq!(args[10], vec![DataType::Int as u8]);
        assert_eq!(args[11], 41i32.to_be_bytes());
        assert_eq!(args[12], vec![DataType::String as u8]);
        assert_eq!(args[13], b"x'\0");
    }

    #[test]
    fn test_execute_encodes_each_value_as_a_type_and_a_value_argument() {
        let cas = [0; SIZE_CAS_INFO];
        let cases: Vec<(Value, DataType, Vec<u8>)> = vec![
            (Value::Null, DataType::Null, vec![]),
            (
                Value::Short(-2),
                DataType::Short,
                (-2i16).to_be_bytes().to_vec(),
            ),
            (
                Value::Bool(true),
                DataType::Short,
                1i16.to_be_bytes().to_vec(),
            ),
            (
                Value::Long(1 << 40),
                DataType::Bigint,
                (1i64 << 40).to_be_bytes().to_vec(),
            ),
            (
                Value::Float(1.5),
                DataType::Float,
                1.5f32.to_be_bytes().to_vec(),
            ),
            (
                Value::Double(2.5),
                DataType::Double,
                2.5f64.to_be_bytes().to_vec(),
            ),
            (Value::Bytes(vec![1, 2, 3]), DataType::VarBit, vec![1, 2, 3]),
            (
                Value::Date {
                    year: 2024,
                    month: 2,
                    day: 29,
                },
                DataType::Date,
                [2024i16, 2, 29]
                    .iter()
                    .flat_map(|v| v.to_be_bytes())
                    .collect(),
            ),
            (
                Value::Time {
                    hour: 1,
                    minute: 2,
                    second: 3,
                },
                DataType::Time,
                [0i16, 0, 0, 1, 2, 3]
                    .iter()
                    .flat_map(|v| v.to_be_bytes())
                    .collect(),
            ),
            (
                Value::Timestamp {
                    year: 2024,
                    month: 2,
                    day: 29,
                    hour: 1,
                    minute: 2,
                    second: 3,
                },
                DataType::Timestamp,
                [2024i16, 2, 29, 1, 2, 3]
                    .iter()
                    .flat_map(|v| v.to_be_bytes())
                    .collect(),
            ),
            (
                Value::Datetime {
                    year: 2024,
                    month: 2,
                    day: 29,
                    hour: 1,
                    minute: 2,
                    second: 3,
                    ms: 456,
                },
                DataType::Datetime,
                [2024i16, 2, 29, 1, 2, 3, 456]
                    .iter()
                    .flat_map(|v| v.to_be_bytes())
                    .collect(),
            ),
        ];
        for (value, ty, bytes) in cases {
            let args = split_args(&write_execute(
                1,
                StatementType::Insert,
                std::slice::from_ref(&value),
                true,
                &cas,
            ));
            assert_eq!(args.len(), 12, "{value:?}");
            assert_eq!(args[10], vec![ty as u8], "type of {value:?}");
            assert_eq!(args[11], bytes, "value of {value:?}");
        }
    }

    #[test]
    fn test_check_bind_params() {
        let one = [Value::Int(1)];
        assert!(check_bind_params(0, &[]).is_ok());
        assert!(check_bind_params(1, &one).is_ok());
        assert!(check_bind_params(2, &one).is_err());
        assert!(check_bind_params(0, &one).is_err());
        assert!(check_bind_params(-1, &[]).is_err());
        assert!(check_bind_params(1, &[Value::Bytes(vec![1])]).is_ok());
        let err = check_bind_params(1, &[Value::Bytes(vec![])]).unwrap_err();
        assert!(err.to_string().contains("empty byte string"), "{err}");
    }

    fn encoded(value: impl Into<Value>) -> Vec<u8> {
        encode_bind_params(&[value.into()])
    }

    #[test]
    fn collections_are_bound_as_element_type_and_elements() {
        let elements = [
            8, 0, 0, 0, 4, 0, 0, 0, 1, // INT 1
            0, 0, 0, 0, // NULL
        ];
        for (kind, code) in [
            (CollectionKind::Set, 16),
            // The server refuses 17 for a MULTISET and converts a SEQUENCE.
            (CollectionKind::Multiset, 18),
            (CollectionKind::Sequence, 18),
        ] {
            let mut expected = vec![0, 0, 0, 1, code, 0, 0, 0, elements.len() as u8];
            expected.extend(elements);
            assert_eq!(encoded(Collection::new(kind, [Some(1), None])), expected);
        }
    }

    #[test]
    fn lob_and_object_references_are_bound_as_received() {
        let lob = Lob {
            kind: LobKind::Clob,
            size: 2,
            locator: "f".to_string(),
        };
        let expected = [
            0, 0, 0, 1, 24, 0, 0, 0, 18, 0, 0, 0, 34, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 2, b'f', 0,
        ];
        assert_eq!(encoded(lob), expected);
        let oid = Oid {
            page: 4289,
            slot: 2,
            volume: 0,
        };
        let expected = [0, 0, 0, 1, 19, 0, 0, 0, 8, 0, 0, 0x10, 0xC1, 0, 2, 0, 0];
        assert_eq!(encoded(oid), expected);
    }

    #[test]
    fn collections_that_cannot_be_bound_are_rejected() {
        let check = |elements: Vec<Value>| {
            let value = Collection::new(CollectionKind::Set, elements);
            check_bind_params(1, &[value.into()]).map_err(|e| e.to_string())
        };
        assert!(check(vec![1.into(), Value::Null, 2.into()]).is_ok());
        // The check compares the CAS types, not the Rust variants: `Bool`
        // and `Short` both bind as `SMALLINT`, so this mix is fine...
        assert!(check(vec![Value::Bool(true), Value::Null, Value::Short(2)]).is_ok());
        // ...but `Short` and `Int` bind as different types, so it is not.
        let error = check(vec![Value::Short(2), Value::Int(2)]).unwrap_err();
        assert!(error.contains("parameter 1 is a collection with elements of different types"));
        let error = check(vec![1.into(), "a".into()]).unwrap_err();
        assert!(error.contains("parameter 1 is a collection with elements of different types"));
        let inner = Collection::new(CollectionKind::Set, [1]);
        assert!(check(vec![inner.into()]).is_err());
        assert!(check(vec![Value::Bytes(Vec::new())]).is_err());
    }
}

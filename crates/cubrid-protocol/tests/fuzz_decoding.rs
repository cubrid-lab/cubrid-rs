//! Deterministic mutation testing of every response decoder.
//!
//! Each valid seed is truncated at every length, has extreme integers written
//! over every offset, and is then randomly mutated with a fixed-seed generator.
//! A decoder may return `Ok` or `Err`; it must never panic or abort.
//!
//! Run longer with `FUZZ_ITERATIONS=1000000 cargo test --release -p cubrid-protocol --test fuzz_decoding`.

use std::panic::{catch_unwind, AssertUnwindSafe};

use cubrid_protocol::codec::{PacketReader, PacketWriter};
use cubrid_protocol::constants::{DataType, StatementType};
use cubrid_protocol::frame::checked_frame_len;
use cubrid_protocol::handshake::{parse_get_db_version, parse_open_database};
use cubrid_protocol::response::*;
use cubrid_protocol::types::ColumnMetaData;

const DEFAULT_ITERATIONS: usize = 20_000;

/// Every value type the row decoder knows.
const TYPES: &[DataType] = &[
    DataType::Null,
    DataType::Char,
    DataType::String,
    DataType::NChar,
    DataType::VarNChar,
    DataType::Bit,
    DataType::VarBit,
    DataType::Numeric,
    DataType::Int,
    DataType::Short,
    DataType::Monetary,
    DataType::Float,
    DataType::Double,
    DataType::Date,
    DataType::Time,
    DataType::Timestamp,
    DataType::Set,
    DataType::Multiset,
    DataType::Sequence,
    DataType::Object,
    DataType::Bigint,
    DataType::Datetime,
    DataType::Blob,
    DataType::Clob,
    DataType::Enum,
];

fn value_width(data_type: DataType) -> usize {
    match data_type {
        DataType::Short => 2,
        DataType::Null | DataType::Int | DataType::Float => 4,
        DataType::Date | DataType::Time => 6,
        DataType::Bigint | DataType::Double | DataType::Monetary => 8,
        DataType::Timestamp => 12,
        DataType::Datetime => 14,
        DataType::Object => 8,
        // Element type, count and one empty element.
        DataType::Set | DataType::Multiset | DataType::Sequence => 9,
        // Type, content size, locator size and a one-byte locator.
        DataType::Blob | DataType::Clob => 17,
        _ => 3,
    }
}

fn column_meta(w: &mut PacketWriter, data_type: DataType) {
    // The two-byte form that current servers send.
    let collection = match data_type {
        DataType::Set => 0x20,
        DataType::Multiset => 0x40,
        DataType::Sequence => 0x60,
        _ => 0,
    };
    w.write_byte(0x80 | collection);
    w.write_byte(if collection == 0 {
        data_type as u8
    } else {
        DataType::Int as u8
    });
    w.write_short(0);
    w.write_int(10);
    for name in ["c", "c", "t"] {
        w.write_null_term_string(name);
    }
    w.write_byte(1);
    w.write_null_term_string("");
    w.write_filler(7);
}

fn rows(w: &mut PacketWriter, call: bool) {
    w.write_int(1); // row index
    w.write_filler(8); // OID
    for &data_type in TYPES {
        let prefix = usize::from(call || data_type == DataType::Null);
        let width = value_width(data_type);
        w.write_int((width + prefix) as i32);
        if prefix == 1 {
            w.write_byte(if data_type == DataType::Null {
                DataType::Int as u8
            } else {
                data_type as u8
            });
        }
        match data_type {
            DataType::Set | DataType::Multiset | DataType::Sequence => {
                w.write_byte(DataType::Int as u8);
                w.write_int(1);
                w.write_int(0);
            }
            DataType::Blob | DataType::Clob => {
                w.write_int(if data_type == DataType::Blob { 33 } else { 34 });
                w.write_long(0);
                w.write_null_term_string("");
            }
            // Zero bytes are valid for every numeric, temporal and string type.
            _ => w.write_filler(width),
        }
    }
}

fn result_info(w: &mut PacketWriter) {
    w.write_byte(StatementType::Insert as u8);
    w.write_int(1);
    w.write_filler(8 + 4 + 4);
}

/// `[CAS_INFO][response code]` followed by `body`.
fn reply(code: i32, body: impl FnOnce(&mut PacketWriter)) -> Vec<u8> {
    let mut w = PacketWriter::new();
    w.write_filler(4);
    w.write_int(code);
    body(&mut w);
    w.into_bytes()
}

fn columns_block(w: &mut PacketWriter) {
    w.write_int(0); // cache lifetime
    w.write_byte(StatementType::Select as u8);
    w.write_int(0); // bind count
    w.write_byte(0); // updatable
    w.write_int(TYPES.len() as i32);
    for &data_type in TYPES {
        column_meta(w, data_type);
    }
}

fn seeds() -> Vec<Vec<u8>> {
    vec![
        reply(1, |w| {
            columns_block(w);
            w.write_int(1); // total
            w.write_byte(0);
            w.write_int(1); // result count
            result_info(w);
            w.write_byte(0);
            w.write_int(0); // shard id
            w.write_int(0); // fetch code
            w.write_int(1); // tuples
            rows(w, false);
        }),
        reply(1, columns_block), // PREPARE
        reply(1, |w| {
            // EXECUTE
            w.write_byte(0);
            w.write_int(1);
            result_info(w);
            w.write_byte(0);
            w.write_int(0);
            w.write_int(0);
            w.write_int(1);
            rows(w, false);
        }),
        reply(0, |w| {
            // FETCH
            w.write_int(1);
            rows(w, false);
        }),
        reply(0, |w| {
            // FETCH from CALL
            w.write_int(1);
            rows(w, true);
        }),
        reply(-1, |w| {
            // error reply
            w.write_int(-493);
            w.write_raw_bytes(b"syntax error\0");
        }),
        reply(0, |w| w.write_filler(20)), // open database
        reply(5, |w| w.write_raw_bytes(b"11.4\0")),
    ]
}

fn columns() -> Vec<ColumnMetaData> {
    let mut w = PacketWriter::new();
    for &data_type in TYPES {
        column_meta(&mut w, data_type);
    }
    let bytes = w.into_bytes();
    parse_column_metadata(&mut PacketReader::new(&bytes), TYPES.len() as i32).unwrap()
}

/// Feed one input to every decoder.
fn decode_all(input: &[u8], columns: &[ColumnMetaData]) {
    for version in [0, 7] {
        let _ = parse_prepare_and_execute(input, version);
        for stmt in [StatementType::Select, StatementType::Call] {
            let _ = parse_execute(input, columns, stmt, version);
        }
    }
    let _ = parse_prepare(input);
    for stmt in [StatementType::Select, StatementType::Call] {
        let _ = parse_fetch(input, columns, stmt);
    }
    let _ = parse_get_last_insert_id(input);
    let _ = parse_open_database(input);
    let _ = parse_get_db_version(input);

    let count = input
        .get(..4)
        .map_or(0, |b| i32::from_be_bytes(b.try_into().unwrap()));
    let _ = checked_frame_len(count as u32);
    let body = input.get(4..).unwrap_or_default();
    let _ = parse_column_metadata(&mut PacketReader::new(body), count);
    let _ = parse_result_infos(&mut PacketReader::new(body), count);
    let _ = parse_row_data(
        &mut PacketReader::new(body),
        count,
        columns,
        StatementType::Select,
    );
}

fn check(input: &[u8], columns: &[ColumnMetaData]) {
    let outcome = catch_unwind(AssertUnwindSafe(|| decode_all(input, columns)));
    assert!(outcome.is_ok(), "a decoder panicked on {input:02x?}");
}

#[test]
fn seeds_are_valid() {
    let seeds = seeds();
    let columns = columns();
    assert!(parse_prepare_and_execute(&seeds[0], 7).is_ok());
    assert!(parse_prepare(&seeds[1]).is_ok());
    assert!(parse_execute(&seeds[2], &columns, StatementType::Select, 7).is_ok());
    assert!(parse_fetch(&seeds[3], &columns, StatementType::Select).is_ok());
    assert!(parse_fetch(&seeds[4], &columns, StatementType::Call).is_ok());
    assert!(parse_open_database(&seeds[6]).is_ok());
    assert!(parse_get_db_version(&seeds[7]).is_ok());
}

#[test]
fn truncated_and_extreme_values_never_panic() {
    let columns = columns();
    for seed in seeds() {
        for len in 0..=seed.len() {
            check(&seed[..len], &columns);
        }
        for offset in 0..seed.len().saturating_sub(3) {
            for extreme in [i32::MIN, -1, 0, 1 << 30, i32::MAX] {
                let mut input = seed.clone();
                input[offset..offset + 4].copy_from_slice(&extreme.to_be_bytes());
                check(&input, &columns);
            }
        }
    }
}

#[test]
fn random_mutations_never_panic() {
    let columns = columns();
    let seeds = seeds();
    let iterations = std::env::var("FUZZ_ITERATIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_ITERATIONS);
    // xorshift64 with a fixed seed: every run sees the same inputs.
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % bound.max(1) as u64) as usize
    };
    for _ in 0..iterations {
        let mut input = seeds[next(seeds.len())].clone();
        for _ in 0..=next(8) {
            match next(4) {
                0 if !input.is_empty() => {
                    let at = next(input.len());
                    input[at] ^= 1 << next(8);
                }
                1 if !input.is_empty() => {
                    let at = next(input.len());
                    input[at] = next(256) as u8;
                }
                2 => input.truncate(next(input.len() + 1)),
                _ => {
                    let at = next(input.len() + 1);
                    input.insert(at, next(256) as u8);
                }
            }
        }
        check(&input, &columns);
    }
}

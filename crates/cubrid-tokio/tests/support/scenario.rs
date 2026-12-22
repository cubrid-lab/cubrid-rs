//! The recorded session as run by the Tokio client: the same calls, in the same
//! order, as `cubrid-client/tests/support/scenario.rs`.

use cubrid_protocol::value::Value;
use cubrid_tokio::{Client, Error};

pub const ROWS: i32 = 60;

/// The line for an error the scenario provokes. Anything but a server reply
/// (a lost connection, say) ends the run.
fn server_error(err: Error) -> Result<String, Error> {
    match err {
        Error::Protocol(cubrid_protocol::ProtocolError::ServerError { code, .. })
        | Error::ServerError { code, .. } => Ok(format!("server error {code}")),
        other => Err(other),
    }
}

/// Run the session, appending one line per observable result.
pub async fn run(client: &mut Client, log: &mut Vec<String>) -> Result<(), Error> {
    client.execute("DROP TABLE IF EXISTS replay_t", &[]).await?;
    client
        .execute(
            "CREATE TABLE replay_t (id INT PRIMARY KEY, name VARCHAR(40), score DOUBLE)",
            &[],
        )
        .await?;

    let mut insert = client
        .prepare("INSERT INTO replay_t VALUES (?, ?, ?)")
        .await?;
    for (id, name, score) in [
        (1, Value::from("alpha"), Value::Double(1.5)),
        (2, Value::from("o'quote ?"), Value::Null),
        (3, Value::Null, Value::Double(-2.25)),
    ] {
        let n = insert
            .execute(client, &[Value::Int(id), name, score])
            .await?;
        log.push(format!("insert {n}"));
    }
    insert.close(client).await?;

    let rows = client
        .query(
            "SELECT id, name, score FROM replay_t WHERE id >= ? ORDER BY id",
            &[Value::Int(1)],
        )
        .await?;
    log.push(format!("rows {:?}", rows.rows));

    client.set_auto_commit(false);
    let values: Vec<String> = (4..=ROWS).map(|id| format!("({id})")).collect();
    client
        .execute(
            &format!("INSERT INTO replay_t (id) VALUES {}", values.join(",")),
            &[],
        )
        .await?;
    client.commit().await?;
    client.execute("DELETE FROM replay_t", &[]).await?;
    client.rollback().await?;
    client.set_auto_commit(true);

    // Larger than one reply batch, so this needs FETCH.
    let all = client
        .query("SELECT id, REPEAT('x', 500) FROM replay_t ORDER BY id", &[])
        .await?;
    log.push(format!(
        "fetched {} last id {:?}",
        all.rows.len(),
        all.rows.last().map(|row| &row[0])
    ));

    match client.execute("SELEC nothing", &[]).await {
        Ok(_) => log.push("syntax error was accepted".to_string()),
        Err(err) => log.push(server_error(err)?),
    }
    match client
        .execute("INSERT INTO replay_t (id) VALUES (1)", &[])
        .await
    {
        Ok(_) => log.push("duplicate key was accepted".to_string()),
        Err(err) => log.push(server_error(err)?),
    }
    client.execute("DROP TABLE replay_t", &[]).await?;
    log.push("dropped".to_string());
    Ok(())
}

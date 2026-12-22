//! Runs the replay scenario against a live server, normally through
//! `tests/replay_tools/record_proxy.py`. See `docs/DEVELOPMENT_SETUP.md`.

#[path = "../tests/support/scenario.rs"]
mod scenario;

fn main() -> Result<(), cubrid_client::Error> {
    let dsn = std::env::args().nth(1).expect("usage: record_replay <dsn>");
    let mut client = cubrid_client::Client::connect(&dsn)?;
    let mut log = Vec::new();
    scenario::run(&mut client, &mut log)?;
    client.close()?;
    println!("{}", log.join("\n"));
    Ok(())
}

//! The thread-safety contract of the public handles (docs/RUST_NATIVE_DRIVER_DESIGN.md).
//! Removing one of these bounds is a breaking change.

fn send<T: Send>() {}
fn send_sync<T: Send + Sync>() {}

#[test]
fn public_handles_can_move_between_threads() {
    send_sync::<cubrid_client::Client>();
    send_sync::<cubrid_client::Statement>();
    send_sync::<cubrid_client::Transaction<'_>>();
    send_sync::<cubrid_client::BorrowedStatement<'_>>();
    send_sync::<cubrid_tokio::Client>();
    send_sync::<cubrid_tokio::Statement>();
    send_sync::<cubrid_tokio::Transaction<'_>>();
    send_sync::<cubrid_tokio::BorrowedStatement<'_>>();
    send_sync::<cubrid_pool::SyncPool>();
    send_sync::<cubrid_pool::AsyncPool>();
    send::<cubrid_pool::SyncPooledConnection>();
    send::<cubrid_pool::AsyncPooledConnection>();
}

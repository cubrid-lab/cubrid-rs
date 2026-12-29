//! A lease that is returned with a dropped transaction or statement gives the next borrower
//! a clean session, or none.

#[path = "../../cubrid-client/tests/support/scripted_cas.rs"]
mod scripted_cas;

use cubrid_pool::{AsyncPool, PoolConfig, SyncPool};
use scripted_cas::*;

fn one_session(peer: &Peer) -> PoolConfig {
    PoolConfig::new(&peer.dsn).max_size(1).min_idle(1)
}

#[test]
fn a_sync_lease_is_rolled_back_once_and_lent_again() {
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION, DONE, PREPARED, DONE]);
    let pool = SyncPool::new(one_session(&peer)).unwrap();
    let mut lease = pool.get().unwrap();
    let mut tx = lease.transaction().unwrap();
    tx.execute("EVALUATE 1.50", &[]).unwrap();
    drop(tx);
    drop(lease);
    assert_eq!(pool.status().idle_count, 1);

    let mut lease = pool.get().unwrap();
    assert!(lease.auto_commit() && !lease.in_transaction());
    drop(lease.statement("EVALUATE 1.50").unwrap());
    drop(lease);
    pool.close();
    assert_eq!(
        peer.requests(),
        [
            PREPARE_AND_EXECUTE,
            CLOSE_HANDLE,
            ROLLED_BACK,
            PREPARE,
            CLOSE_HANDLE
        ]
    );
}

#[test]
fn a_sync_lease_that_cannot_be_rolled_back_is_discarded() {
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION, REFUSED]);
    let pool = SyncPool::new(one_session(&peer)).unwrap();
    let mut lease = pool.get().unwrap();
    let mut tx = lease.transaction().unwrap();
    tx.execute("EVALUATE 1.50", &[]).unwrap();
    drop(tx);
    drop(lease);
    assert_eq!(pool.status().total(), 0);
    assert_eq!(
        peer.requests(),
        [PREPARE_AND_EXECUTE, CLOSE_HANDLE, ROLLED_BACK]
    );
}

#[tokio::test]
async fn an_async_lease_that_owes_a_rollback_is_discarded() {
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION]);
    let pool = AsyncPool::new(one_session(&peer)).await.unwrap();
    let mut lease = pool.get().await.unwrap();
    let mut tx = lease.transaction().unwrap();
    tx.execute("EVALUATE 1.50", &[]).await.unwrap();
    drop(tx);
    drop(lease);
    assert_eq!(pool.status().await.total(), 0);
    // The server rolls back when the socket closes.
    assert_eq!(peer.requests(), [PREPARE_AND_EXECUTE, CLOSE_HANDLE]);
}

#[tokio::test]
async fn an_async_lease_without_a_debt_is_lent_again() {
    let peer = start(&[
        EVALUATED,
        DONE_IN_TRANSACTION,
        DONE,
        PREPARED,
        DONE,
        PREPARED,
    ]);
    let pool = AsyncPool::new(one_session(&peer)).await.unwrap();
    let mut lease = pool.get().await.unwrap();
    let mut tx = lease.transaction().unwrap();
    tx.execute("EVALUATE 1.50", &[]).await.unwrap();
    tx.rollback().await.unwrap();
    drop(lease.transaction().unwrap());
    drop(lease);
    assert_eq!(pool.status().await.idle_count, 1);

    let mut lease = pool.get().await.unwrap();
    assert!(lease.auto_commit() && !lease.in_transaction());
    drop(lease.statement("EVALUATE 1.50").await.unwrap());
    drop(lease);
    // The first request of the next borrower closes the handle that is still open.
    let mut lease = pool.get().await.unwrap();
    lease.prepare("EVALUATE 1.50").await.unwrap();
    drop(lease);
    pool.close().await;
    assert_eq!(
        peer.requests(),
        [
            PREPARE_AND_EXECUTE,
            CLOSE_HANDLE,
            ROLLED_BACK,
            PREPARE,
            CLOSE_HANDLE,
            PREPARE
        ]
    );
}

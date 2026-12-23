//! A run happens once even when the database connection is lost: halfway through the operation,
//! which rolls everything back, or while it commits, when the server has committed but its reply
//! never arrives, so the run looks failed and must not be repeated.
//!
//! These tests need a server, because SQLite has no connection to lose, so they are ignored by
//! default: set `POSTGRES_URL` or `MYSQL_URL` and pass `--include-ignored`.

mod support;

use laravel::db;
use laravel::testing::prelude::*;
use laravel_operations::{Operation, Operations, Scope, Target};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use support::*;

const BACKFILL: &str = "2099_01_01_000001_backfill";

/// Writes two widgets named after the attempt, so a repeated or half-applied one shows.
struct Backfill {
    is_async: bool,
    /// Whether the first attempt loses its connection between the two writes.
    loses_connection: bool,
    attempts: AtomicUsize,
}

impl Operation for Backfill {
    fn scope(&self) -> Scope {
        Scope::Central
    }

    fn is_async(&self) -> bool {
        self.is_async
    }

    async fn process(&self, _target: &Target) -> laravel::Result<()> {
        let attempt = self.attempts.fetch_add(1, Ordering::SeqCst) + 1;
        write_widget(&format!("first of attempt {attempt}")).await?;
        if self.loses_connection && attempt == 1 {
            let connection = db::default_connection()?;
            let kill = match connection.driver() {
                db::Driver::Postgres => "SELECT pg_terminate_backend(pg_backend_pid())",
                _ => "KILL CONNECTION_ID()",
            };
            // Its own error is dropped: the next write is the one to find the connection lost.
            assert!(connection.query(kill).statement().await.is_err());
        }
        write_widget(&format!("second of attempt {attempt}")).await
    }
}

fn backfill(is_async: bool, loses_connection: bool) -> Operations {
    Operations::new().add(
        BACKFILL,
        Backfill {
            is_async,
            loses_connection,
            attempts: AtomicUsize::new(0),
        },
    )
}

/// An application on a database of its own, reached through a proxy that can lose a reply. The
/// `sync` queue connection runs a job as soon as it is pushed.
async fn application(operations: Operations) -> (Application, Proxy) {
    let url = fresh_database("app");
    assert!(
        !url.starts_with("sqlite"),
        "this test needs a server: set POSTGRES_URL or MYSQL_URL"
    );
    let proxy = Proxy::start(&url);
    let app = configured_on(
        &proxy.url,
        operations,
        &[("QUEUE_CONNECTION", "sync")],
        |_| {},
    );
    migrate(&app).await;
    (app, proxy)
}

/// The widgets written, and whether the operation's run completed, if it was recorded.
async fn state(app: &Application) -> (Vec<String>, Option<bool>) {
    app.scope(async || {
        let widgets = db::table("widgets")
            .order_by(db::col("name").asc())
            .pluck::<String>("name")
            .await?;
        let completed: Vec<Option<laravel::time::Timestamp>> = db::table("one_time_operations")
            .pluck("completed_at")
            .await?;
        assert!(completed.len() <= 1, "{completed:?}");
        Ok::<_, laravel::Error>((widgets, completed.first().map(Option::is_some)))
    })
    .await
    .unwrap()
}

/// What `attempt` leaves when it is the only one applied.
fn applied(attempt: usize) -> (Vec<String>, Option<bool>) {
    let widgets = ["first", "second"].map(|widget| format!("{widget} of attempt {attempt}"));
    (widgets.to_vec(), Some(true))
}

#[laravel::test]
#[ignore = "needs a server: set POSTGRES_URL or MYSQL_URL"]
async fn a_synchronous_run_that_loses_its_connection_is_rolled_back_and_runs_again() {
    let (app, _proxy) = application(backfill(false, true)).await;

    app.command("operations:process").await.assert_failed();
    assert_eq!(state(&app).await, (vec![], None));

    app.command("operations:process").await.assert_successful();
    assert_eq!(state(&app).await, applied(2));
}

#[laravel::test]
#[ignore = "needs a server: set POSTGRES_URL or MYSQL_URL"]
async fn a_job_that_loses_its_connection_leaves_its_run_due_and_runs_again() {
    let (app, _proxy) = application(backfill(true, true)).await;

    app.command("operations:process").await.assert_failed();
    assert_eq!(state(&app).await, (vec![], Some(false)));

    app.command("operations:process").await.assert_successful();
    assert_eq!(state(&app).await, applied(2));
}

#[laravel::test]
#[ignore = "needs a server: set POSTGRES_URL or MYSQL_URL"]
async fn a_synchronous_run_whose_commit_reply_is_lost_does_not_run_again() {
    let (app, proxy) = application(backfill(false, false)).await;

    proxy.lose_reply_to_commit(1);
    app.command("operations:process").await.assert_failed();
    assert!(proxy.lost_it());
    assert_eq!(state(&app).await, applied(1));

    app.command("operations:process").await.assert_successful();
    assert_eq!(state(&app).await, applied(1));
}

#[laravel::test]
#[ignore = "needs a server: set POSTGRES_URL or MYSQL_URL"]
async fn a_job_whose_commit_reply_is_lost_does_not_run_again() {
    let (app, proxy) = application(backfill(true, false)).await;

    // The first commit records the queued run, and the second is the job's.
    proxy.lose_reply_to_commit(2);
    app.command("operations:process").await.assert_failed();
    assert!(proxy.lost_it());
    assert_eq!(state(&app).await, applied(1));

    app.command("operations:process").await.assert_successful();
    assert_eq!(state(&app).await, applied(1));
}

#[laravel::test]
#[ignore = "needs a server: set POSTGRES_URL or MYSQL_URL"]
async fn a_queued_run_whose_record_reply_is_lost_is_pushed_by_the_next_run() {
    let (app, proxy) = application(backfill(true, false)).await;

    proxy.lose_reply_to_commit(1);
    app.command("operations:process").await.assert_failed();
    assert!(proxy.lost_it());
    assert_eq!(state(&app).await, (vec![], Some(false)));

    app.command("operations:process")
        .await
        .assert_successful()
        .assert_output_contains("DISPATCHED again");
    assert_eq!(state(&app).await, applied(1));
}

/// A proxy in front of the server that can lose its reply to a commit.
struct Proxy {
    /// The database's URL through the proxy.
    url: String,
    fault: Arc<Fault>,
}

#[derive(Default)]
struct Fault {
    /// How many commits to go until the one whose reply is lost; 0 for none.
    commits: AtomicUsize,
    lost: AtomicBool,
}

impl Proxy {
    fn start(url: &str) -> Self {
        let start = url.find("://").unwrap() + 3;
        let end = url[start..].find('/').unwrap() + start;
        let host = url[start..end]
            .rfind('@')
            .map_or(start, |at| start + at + 1);
        let path = url[end..].split('?').next().unwrap();
        // Without TLS, which would hide the commits from the proxy.
        let (port, plain) = if url.starts_with("mysql") {
            (3306, "ssl-mode=disabled")
        } else {
            (5432, "sslmode=disable")
        };
        let mut server = url[host..end].to_owned();
        if !server.contains(':') {
            server = format!("{server}:{port}");
        }

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxied = listener.local_addr().unwrap();
        let fault = Arc::new(Fault::default());
        let shared = Arc::clone(&fault);
        std::thread::spawn(move || {
            for client in listener.incoming() {
                serve(
                    client.unwrap(),
                    TcpStream::connect(&server).unwrap(),
                    &shared,
                );
            }
        });
        Self {
            url: format!("{}{proxied}{path}?{plain}", &url[..host]),
            fault,
        }
    }

    /// Lose the reply to the `nth` commit from now on, and the connection with it.
    fn lose_reply_to_commit(&self, nth: usize) {
        self.fault.commits.store(nth, Ordering::SeqCst);
    }

    fn lost_it(&self) -> bool {
        self.fault.lost.load(Ordering::SeqCst)
    }
}

/// Copy both ways between a client and the server, one thread each, until either side closes.
fn serve(client: TcpStream, server: TcpStream, fault: &Arc<Fault>) {
    let losing = Arc::new(AtomicBool::new(false));
    let (mut from_client, mut to_server) =
        (client.try_clone().unwrap(), server.try_clone().unwrap());
    let (seen, lose) = (Arc::clone(fault), Arc::clone(&losing));
    std::thread::spawn(move || {
        copy(&mut from_client, &mut to_server, |sent| {
            if sent.windows(6).any(|window| window == b"COMMIT")
                && seen
                    .commits
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                        left.checked_sub(1)
                    })
                    == Ok(1)
            {
                lose.store(true, Ordering::SeqCst);
            }
            true
        });
    });
    let (mut from_server, mut to_client) = (server, client);
    let seen = Arc::clone(fault);
    std::thread::spawn(move || {
        // The client waits for each reply, so the next one after the commit is the commit's.
        copy(&mut from_server, &mut to_client, |_| {
            let lose = losing.load(Ordering::SeqCst);
            seen.lost.fetch_or(lose, Ordering::SeqCst);
            !lose
        });
    });
}

/// Copy what `from` sends to `to` while `forward` agrees, then close both.
fn copy(from: &mut TcpStream, to: &mut TcpStream, mut forward: impl FnMut(&[u8]) -> bool) {
    let mut buffer = vec![0; 65536];
    while let Ok(read @ 1..) = from.read(&mut buffer) {
        if !forward(&buffer[..read]) || to.write_all(&buffer[..read]).is_err() {
            break;
        }
    }
    // Either side may have closed its socket already.
    let _ = from.shutdown(Shutdown::Both);
    let _ = to.shutdown(Shutdown::Both);
}

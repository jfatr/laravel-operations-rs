//! `operations:process --isolated` and the cache store it locks in.

mod support;

use laravel::config::cache::StoreConfig;
use laravel::testing::prelude::*;
use support::*;

/// An app whose default cache store is a failover over `stores`, with `isolation_store` as
/// `OPERATIONS_ISOLATION_STORE` when given.
fn application(stores: [&'static str; 2], isolation_store: Option<&str>) -> Application {
    let mut envs = vec![("CACHE_STORE", "chain")];
    if let Some(store) = isolation_store {
        envs.push(("OPERATIONS_ISOLATION_STORE", store));
    }
    configured(
        laravel_operations::Operations::new(),
        &envs,
        move |config| {
            config
                .cache
                .add_store("chain", StoreConfig::failover(stores));
        },
    )
}

/// A failover store takes every lock in its first store, here the per-process `memory` one.
fn sqlite_memory_first_failover() -> Application {
    application(["memory", "database"], None)
}

fn sqlite_database_first_failover() -> Application {
    application(["database", "memory"], None)
}

fn sqlite_misspelled_isolation_store() -> Application {
    application(["database", "memory"], Some("redsi"))
}

#[laravel::test(app = sqlite_memory_first_failover)]
async fn isolated_refuses_a_failover_store_that_locks_in_memory(app: Application) {
    migrate(&app).await;

    app.command("operations:process --isolated")
        .await
        .assert_failed()
        .assert_error_output_contains(
            "needs a cache store shared by every process; \"chain\" keeps its locks in \"memory\"",
        );
}

#[laravel::test(app = sqlite_database_first_failover)]
async fn isolated_accepts_a_failover_store_that_locks_in_the_database(app: Application) {
    migrate(&app).await;

    app.command("operations:process --isolated")
        .await
        .assert_successful();
}

#[laravel::test(app = sqlite_misspelled_isolation_store)]
async fn isolated_names_a_cache_store_that_does_not_exist(app: Application) {
    migrate(&app).await;

    app.command("operations:process --isolated")
        .await
        .assert_failed()
        .assert_error_output_contains("no cache store is named \"redsi\"");
}

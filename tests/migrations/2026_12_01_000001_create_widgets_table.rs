pub async fn migrate(tx: &mut laravel::db::AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("widgets", |table| {
            table.id();
            table.string("name").unique();
        })
        .await
}

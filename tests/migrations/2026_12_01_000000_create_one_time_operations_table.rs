pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
    laravel_operations::migrate(tx, "one_time_operations").await
}

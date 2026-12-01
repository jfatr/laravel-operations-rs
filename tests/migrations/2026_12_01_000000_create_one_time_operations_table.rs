pub async fn migrate(tx: &mut laravel::db::AnyTransaction<'_>) -> laravel::Result<()> {
    laravel_operations::migrate(tx, "one_time_operations").await
}

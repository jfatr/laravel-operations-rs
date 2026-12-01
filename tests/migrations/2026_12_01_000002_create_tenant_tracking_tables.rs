// One tracking table per tenant, as with one database schema per tenant.
pub async fn migrate(tx: &mut laravel::db::AnyTransaction<'_>) -> laravel::Result<()> {
    laravel_operations::migrate(tx, "acme_one_time_operations").await?;
    laravel_operations::migrate(tx, "globex_one_time_operations").await
}

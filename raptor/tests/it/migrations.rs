use migration::{Migrator, MigratorTrait};
use raptor::entity::{distribution_set_type, software_module_type, target};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, Database, EntityTrait};

const AUTO_ASSIGNMENT: &str = "m20261215_000001_auto_assignment";
const REPORT_ID: &str = "m20261227_000001_report_id";
const CRASH_STACKTRACE: &str = "m20261228_000001_crash_stacktrace";
const HEARTBEAT: &str = "m20261230_000001_heartbeat";

/// How many migrations run before the one called `name`.
fn before(name: &str) -> u32 {
    Migrator::migrations()
        .iter()
        .position(|m| m.name() == name)
        .expect("known migration") as u32
}

#[tokio::test]
async fn migrations_apply_and_seed_types() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    Migrator::up(&db, None).await.unwrap();
    // idempotent
    Migrator::up(&db, None).await.unwrap();

    let sm_types = software_module_type::Entity::find().all(&db).await.unwrap();
    let keys: Vec<_> = sm_types.iter().map(|t| t.key.as_str()).collect();
    assert_eq!(keys, ["os", "firmware", "runtime", "application"]);

    let ds_types = distribution_set_type::Entity::find()
        .all(&db)
        .await
        .unwrap();
    let keys: Vec<_> = ds_types.iter().map(|t| t.key.as_str()).collect();
    assert_eq!(keys, ["os", "os_app", "app"]);
}

#[tokio::test]
async fn rollout_migration_up_and_down() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    Migrator::up(&db, None).await.unwrap();
    Migrator::down(&db, None).await.unwrap();
    // back to the initial-only schema
    Migrator::up(&db, None).await.unwrap();
    let sm_types = software_module_type::Entity::find().all(&db).await.unwrap();
    assert_eq!(sm_types.len(), 4);
}

/// Proves the tenant migration actually widened `target.controller_id`'s
/// unique key to `(tenant, controller_id)`: before it, a second tenant
/// couldn't register a device sharing a `controllerId` with one in another
/// tenant — the two would silently collapse into the same row.
#[tokio::test]
async fn controller_id_is_unique_per_tenant_not_globally() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    Migrator::up(&db, None).await.unwrap();

    let base = target::ActiveModel {
        controller_id: Set("shared-id".into()),
        name: Set("dev".into()),
        security_token: Set("tok".into()),
        created_at: Set(0),
        updated_at: Set(0),
        ..Default::default()
    };

    let mut a = base.clone();
    a.tenant = Set("acme".into());
    a.insert(&db).await.unwrap();

    let mut b = base;
    b.tenant = Set("globex".into());
    b.insert(&db).await.unwrap();

    let rows = target::Entity::find().all(&db).await.unwrap();
    assert_eq!(rows.len(), 2);
}

/// Usernames are unique per tenant via the named `users_tenant_username`
/// index, so the same name can exist in two tenants but not twice in one.
#[tokio::test]
async fn username_is_unique_per_tenant() {
    use raptor::entity::user;
    let db = Database::connect("sqlite::memory:").await.unwrap();
    Migrator::up(&db, None).await.unwrap();

    let base = user::ActiveModel {
        username: Set("alice".into()),
        role: Set("admin".into()),
        source: Set("local".into()),
        enabled: Set(true),
        created_at: Set(0),
        updated_at: Set(0),
        ..Default::default()
    };
    base.clone().insert(&db).await.unwrap();
    assert!(base.clone().insert(&db).await.is_err());

    let mut other = base;
    other.tenant = Set("acme".into());
    other.insert(&db).await.unwrap();
    assert_eq!(user::Entity::find().all(&db).await.unwrap().len(), 2);
}

/// #211: auto-assignments stored on `target_filter` before the upgrade become
/// `running` auto-assignments, and the old endpoints still report them.
#[tokio::test]
async fn filter_auto_assignments_migrate_to_their_own_table() {
    use crate::common;
    use axum::http::StatusCode;
    use sea_orm::ConnectionTrait;
    use tower::ServiceExt;

    let db = crate::common::fresh_db().await;
    Migrator::up(&db, Some(before(AUTO_ASSIGNMENT)))
        .await
        .unwrap();
    for sql in [
        "INSERT INTO distribution_set (id, type_id, name, version, required_migration_step, \
         complete, invalid, created_at, updated_at) \
         SELECT 7, id, 'stable', '1.0', FALSE, TRUE, FALSE, 0, 0 FROM distribution_set_type \
         WHERE key = 'os'",
        "INSERT INTO target_filter (id, name, query, auto_assign_ds_id, auto_assign_action_type, \
         created_at, updated_at) VALUES \
         (1, 'soft-devs', 'controllerId==dev-*', 7, 'soft', 1, 5), \
         (2, 'legacy', 'name==x', 7, NULL, 1, 6), \
         (3, 'plain', 'name==y', NULL, NULL, 1, 1)",
    ] {
        db.execute_unprepared(sql).await.unwrap();
    }
    Migrator::up(&db, None).await.unwrap();
    let (app, st) = common::app_on(db, |_| {});

    let get = |uri: String| {
        let app = app.clone();
        async move {
            let resp = app.oneshot(common::req("GET", &uri, None)).await.unwrap();
            let status = resp.status();
            let body = if status == StatusCode::NO_CONTENT {
                serde_json::Value::Null
            } else {
                common::body_json(resp).await
            };
            (status, body)
        }
    };

    let (_, list) = get("/rest/v1/autoassignments?sort=name:ASC".into()).await;
    assert_eq!(list["total"], 2);
    let legacy = &list["content"][0];
    assert_eq!(legacy["name"], "legacy");
    assert_eq!(legacy["actionType"], "forced");
    let soft = &list["content"][1];
    assert_eq!(soft["name"], "soft-devs");
    assert_eq!(soft["targetFilterQuery"], "controllerId==dev-*");
    assert_eq!(soft["distributionSetId"], 7);
    assert_eq!(soft["actionType"], "soft");
    assert_eq!(soft["status"], "running");
    assert_eq!(soft["confirmationRequired"], true);

    let (_, f) = get("/rest/v1/targetfilters/1".into()).await;
    assert_eq!(f["autoAssignDistributionSet"], 7);
    assert_eq!(f["autoAssignActionType"], "soft");
    let (s, ds) = get("/rest/v1/targetfilters/1/autoAssignDS".into()).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(ds["id"], 7);
    let (s, _) = get("/rest/v1/targetfilters/3/autoAssignDS".into()).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, by_ds) = get("/rest/v1/distributionsets/7/autoAssignTargetFilters".into()).await;
    assert_eq!(by_ds["total"], 2);

    // Migrated rows keep assigning.
    common::create_target(&app, "dev-1").await;
    raptor::domain::auto_assignment::auto_assign_all(&st)
        .await
        .unwrap();
    let (_, assigned) = get("/rest/v1/targets/dev-1/assignedDS".into()).await;
    assert_eq!(assigned["id"], 7);
}

/// `down` puts filter-linked auto-assignments back on their filters.
#[tokio::test]
async fn auto_assignment_migration_down_restores_filter_columns() {
    use sea_orm::{ConnectionTrait, Statement};

    let db = crate::common::fresh_db().await;
    Migrator::up(&db, None).await.unwrap();
    for sql in [
        "INSERT INTO target_filter (id, name, query, created_at, updated_at) \
         VALUES (1, 'f', 'name==x', 0, 0), (2, 'g', 'name==y', 0, 0)",
        "INSERT INTO auto_assignment (name, query, ds_id, action_type, confirmation_required, \
         status, target_filter_id, created_at, updated_at) \
         VALUES ('f', 'name==x', 7, 'soft', TRUE, 'paused', 1, 0, 0), \
         ('standalone', 'name==z', 8, 'forced', TRUE, 'ready', NULL, 0, 0)",
    ] {
        db.execute_unprepared(sql).await.unwrap();
    }
    let undo = Migrator::migrations().len() as u32 - before(AUTO_ASSIGNMENT);
    Migrator::down(&db, Some(undo)).await.unwrap();
    let rows = db
        .query_all_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT auto_assign_ds_id, auto_assign_action_type FROM target_filter ORDER BY id",
        ))
        .await
        .unwrap();
    let got: Vec<(Option<i64>, Option<String>)> = rows
        .iter()
        .map(|r| {
            (
                r.try_get("", "auto_assign_ds_id").unwrap(),
                r.try_get("", "auto_assign_action_type").unwrap(),
            )
        })
        .collect();
    assert_eq!(got, [(Some(7), Some("soft".into())), (None, None)]);
    Migrator::up(&db, None).await.unwrap();
}

/// Reports from before the migration have no id, and any number of them fit
/// under the unique index.
#[tokio::test]
async fn report_id_migration_keeps_existing_reports() {
    use sea_orm::{ConnectionTrait, PaginatorTrait};

    let db = crate::common::fresh_db().await;
    Migrator::up(&db, Some(before(REPORT_ID))).await.unwrap();
    let crash = "INSERT INTO crash_report (target_id, boot_id, occurred_at, program, build_ids, \
                 attachment_type, attachment_sha256, attachment_size, created_at) \
                 VALUES (1, 'b', 5, 'app', '[]', 'coredump', 'aa', 1, 0)";
    let reboot = "INSERT INTO reboot_report (target_id, reason, boot_id, occurred_at, created_at) \
                  VALUES (1, 'unknown', 'b', 5, 0)";
    let target = "INSERT INTO target (id, controller_id, name, security_token, update_status, \
                  created_at, updated_at) VALUES (1, 'dev-1', 'dev-1', 't', 'registered', 0, 0)";
    for sql in [target, crash, crash, reboot, reboot] {
        db.execute_unprepared(sql).await.unwrap();
    }
    Migrator::up(&db, None).await.unwrap();
    db.execute_unprepared(crash).await.unwrap();

    for table in ["crash_report", "reboot_report"] {
        let set = |id: i64| format!("UPDATE {table} SET report_id = 'x' WHERE id = {id}");
        db.execute_unprepared(&set(1)).await.unwrap();
        let e = db.execute_unprepared(&set(2)).await.unwrap_err();
        assert!(e.to_string().to_lowercase().contains("unique"), "{e}");
    }

    let undo = Migrator::migrations().len() as u32 - before(REPORT_ID);
    Migrator::down(&db, Some(undo)).await.unwrap();
    Migrator::up(&db, None).await.unwrap();
    let crashes = raptor::entity::crash_report::Entity::find();
    assert_eq!(crashes.count(&db).await.unwrap(), 3);
}

/// Reports from before the migration read as having one attachment, up and
/// after a round trip down.
#[tokio::test]
async fn crash_stacktrace_migration_keeps_existing_reports() {
    use raptor::entity::crash_report;
    use sea_orm::ConnectionTrait;

    let db = crate::common::fresh_db().await;
    Migrator::up(&db, Some(before(CRASH_STACKTRACE)))
        .await
        .unwrap();
    for sql in [
        "INSERT INTO target (id, controller_id, name, security_token, update_status, \
         created_at, updated_at) VALUES (1, 'dev-1', 'dev-1', 't', 'registered', 0, 0)",
        "INSERT INTO crash_report (target_id, boot_id, occurred_at, program, build_ids, \
         attachment_type, attachment_sha256, attachment_size, created_at) \
         VALUES (1, 'b', 5, 'app', '[]', 'stacktrace', 'aa', 9, 0)",
    ] {
        db.execute_unprepared(sql).await.unwrap();
    }
    let undo = Migrator::migrations().len() as u32 - before(CRASH_STACKTRACE);
    for _ in 0..2 {
        Migrator::up(&db, None).await.unwrap();
        let rows = crash_report::Entity::find().all(&db).await.unwrap();
        let r = &rows[0];
        assert_eq!((rows.len(), r.attachment_size), (1, 9));
        assert_eq!((&r.stacktrace_sha256, r.stacktrace_size), (&None, 0));
        Migrator::down(&db, Some(undo)).await.unwrap();
    }
}

/// What the estimate counted before the migration can't be counted again by a
/// heartbeat, and reads as estimated.
#[tokio::test]
async fn heartbeat_migration_keeps_counted_time() {
    use raptor::entity::{ds_health, target_uptime};
    use sea_orm::ConnectionTrait;

    let db = crate::common::fresh_db().await;
    Migrator::up(&db, Some(before(HEARTBEAT))).await.unwrap();
    for sql in [
        "INSERT INTO target (id, controller_id, name, security_token, update_status, \
         created_at, updated_at) VALUES (1, 'dev-1', 'dev-1', 't', 'registered', 0, 0)",
        "INSERT INTO target_uptime (target_id, last_contact, max_gap_ms, hour, hour_ms, \
         hour_crashed, version) VALUES (1, 1700000000000, 1, 0, 0, false, 0)",
        "INSERT INTO ds_health (ds_id, target_id, uptime_ms, crashed_ms, crashes, \
         abnormal_reboots, since) VALUES (1, 1, 60000, 0, 0, 0, 5)",
    ] {
        db.execute_unprepared(sql).await.unwrap();
    }
    let undo = Migrator::migrations().len() as u32 - before(HEARTBEAT);
    for _ in 0..2 {
        Migrator::up(&db, None).await.unwrap();
        let up = target_uptime::Entity::find()
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(up.counted, "[[0,1700000000000]]");
        assert_eq!(up.measured_until, 0);
        let health = ds_health::Entity::find().one(&db).await.unwrap().unwrap();
        assert_eq!((health.uptime_ms, health.measured_ms), (60000, 0));
        Migrator::down(&db, Some(undo)).await.unwrap();
    }
}

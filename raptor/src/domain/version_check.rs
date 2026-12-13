//! Running-version cross-check (#219): a device can report `finished: success`
//! before it reboots, then fall back to its old A/B slot. When
//! `[ddi] version_attribute` is set, the version the device reports in that
//! attribute is compared with the `version` of its installed distribution
//! set. Targets that don't report the attribute are never flagged.

use crate::entity::{distribution_set, target, target_attribute};
use crate::error::AppError;
use crate::state::AppState;
pub use raptor_api_types::VersionMismatch;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter,
};
use std::collections::HashMap;

/// Compares a reported version with the installed set's. Either side absent
/// means there is nothing to check; surrounding whitespace is ignored.
pub fn compare(reported: Option<&str>, expected: Option<&str>) -> Option<VersionMismatch> {
    let (reported, expected) = (reported?.trim(), expected?.trim());
    (reported != expected).then(|| VersionMismatch {
        reported: reported.to_owned(),
        expected: expected.to_owned(),
    })
}

/// The mismatched targets among `targets`, keyed by target id. Empty when the
/// cross-check is off.
pub async fn mismatches(
    st: &AppState,
    targets: &[target::Model],
) -> Result<HashMap<i64, VersionMismatch>, AppError> {
    let Some(key) = st.cfg.ddi.version_attribute.as_deref() else {
        return Ok(HashMap::new());
    };
    let installed: Vec<(i64, i64)> = targets
        .iter()
        .filter_map(|t| Some((t.id, t.installed_ds_id?)))
        .collect();
    if installed.is_empty() {
        return Ok(HashMap::new());
    }
    let reported: HashMap<i64, String> = target_attribute::Entity::find()
        .filter(target_attribute::Column::Key.eq(key))
        .filter(target_attribute::Column::TargetId.is_in(installed.iter().map(|(t, _)| *t)))
        .all(&st.db)
        .await?
        .into_iter()
        .map(|a| (a.target_id, a.value))
        .collect();
    let versions: HashMap<i64, String> = distribution_set::Entity::find()
        .filter(distribution_set::Column::Id.is_in(installed.iter().map(|(_, ds)| *ds)))
        .all(&st.db)
        .await?
        .into_iter()
        .map(|ds| (ds.id, ds.version))
        .collect();
    Ok(installed
        .into_iter()
        .filter_map(|(t, ds)| {
            let m = compare(
                reported.get(&t).map(String::as_str),
                versions.get(&ds).map(String::as_str),
            )?;
            Some((t, m))
        })
        .collect())
}

/// After a reported success, asks the device to send its attributes again,
/// so the version it reports once it has rebooted gets checked. Only for a
/// target that has reported the attribute before: any other target keeps
/// today's behaviour.
pub async fn request_after_success(st: &AppState, t: &target::Model) -> Result<(), AppError> {
    let Some(key) = st.cfg.ddi.version_attribute.as_deref() else {
        return Ok(());
    };
    if t.request_attributes {
        return Ok(());
    }
    let reports_it = target_attribute::Entity::find()
        .filter(target_attribute::Column::TargetId.eq(t.id))
        .filter(target_attribute::Column::Key.eq(key))
        .count(&st.db)
        .await?
        > 0;
    if reports_it {
        let mut am: target::ActiveModel = t.clone().into();
        am.request_attributes = Set(true);
        am.update(&st.db).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_flags_only_a_differing_reported_version() {
        assert_eq!(compare(Some("2.0"), Some("2.0")), None);
        assert_eq!(compare(Some(" 2.0\n"), Some("2.0")), None);
        assert_eq!(compare(None, Some("2.0")), None);
        assert_eq!(compare(Some("1.0"), None), None);
        assert_eq!(
            compare(Some("1.0"), Some("2.0")),
            Some(VersionMismatch {
                reported: "1.0".into(),
                expected: "2.0".into()
            })
        );
    }
}

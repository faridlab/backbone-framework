//! The ambient-scope helpers that need no database: what `legacy_company_echo` answers with and
//! without a scope in force. Relaying onto a connection needs a live database and is proved in
//! `tests/relay_ambient_scope_live.rs`.

use std::sync::Arc;

use uuid::Uuid;

use super::{current_org_scope, legacy_company_echo, OrgScope, ORG_SCOPE};

#[tokio::test]
async fn no_scope_echoes_the_nil_company() {
    assert!(current_org_scope().is_none());
    assert_eq!(legacy_company_echo(), Uuid::nil());
}

#[tokio::test]
async fn a_bound_scope_echoes_its_legacy_company() {
    let company = Uuid::new_v4();
    let echoed = ORG_SCOPE
        .scope(Arc::new(OrgScope::for_company_unit(company)), async {
            legacy_company_echo()
        })
        .await;

    assert_eq!(echoed, company);
    assert_eq!(
        legacy_company_echo(),
        Uuid::nil(),
        "the scope must not leak"
    );
}

#[tokio::test]
async fn a_scope_without_a_company_ancestor_echoes_the_nil_company() {
    let unit = Uuid::new_v4();
    let scope = OrgScope {
        scope_unit_ids: vec![unit],
        acting_unit_id: unit,
        legacy_company_id: None,
    };

    let echoed = ORG_SCOPE
        .scope(Arc::new(scope), async { legacy_company_echo() })
        .await;

    assert_eq!(echoed, Uuid::nil());
}

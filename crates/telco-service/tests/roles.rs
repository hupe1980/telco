//! The `AsyncAPI` document lists exactly the role contracts the services emit.

#[test]
fn the_asyncapi_role_list_is_what_contractd_emits() {
    let emitted: Vec<(&str, &str, &str)> = telco_service::roles::EMITTED
        .iter()
        .map(|r| (r.name, r.dataschema, r.meaning))
        .collect();
    assert_eq!(emitted, telco::events::ROLES);
}

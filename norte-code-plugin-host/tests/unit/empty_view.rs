//! A prepared empty selection is not an execution grant or a claim about startup code.
use super::Selection;
use crate::{
    BundledInventory, GenerationLease, Plugin, PluginHostAdapter, PluginPublication, Plugins,
};
use norte_code_wire::{PluginId, plugin_manifest::CompositionPolicy};
use std::{collections::BTreeSet, sync::Arc};

fn lease(publication: &PluginPublication) -> Option<GenerationLease> {
    let permit = publication.empty.as_ref()?.upgrade()?;
    Some(GenerationLease::new(&permit))
}

fn packaged() -> (Arc<PluginHostAdapter>, PluginId) {
    struct NoTools;
    impl Plugin for NoTools {
        fn name(&self) -> &'static str {
            "packaged-no-tools"
        }
    }
    let owner = PluginId::new(NoTools.name());
    let bundles = BundledInventory {
        available: [owner.clone()].into(),
        defaults: BTreeSet::new(),
    };
    let mut plugins = Plugins::new();
    plugins.add(Box::new(NoTools));
    let host = PluginHostAdapter::new();
    let empty = CompositionPolicy::default();
    host.try_install_distribution(Arc::new(plugins), &[], &empty, &bundles, None)
        .unwrap();
    (host, owner)
}

#[test]
fn a_prepared_publication_identifies_one_view_not_an_execution_grant() {
    let (host, owner) = packaged();
    let empty = CompositionPolicy::default();
    let registry = host.registry.get().unwrap();
    assert!(!registry.inventory.residents.is_empty());
    assert!(lease(&registry.current().publication).unwrap().active());
    let publish = |policy: &CompositionPolicy| {
        let old = registry.current();
        let mut prepared = None;
        let mut prospective = None;
        host.prepare_using(
            &[],
            Some(policy),
            true,
            Selection::Configured(policy.bundled.as_ref()),
            |candidate| {
                assert!(Arc::ptr_eq(&old, &registry.active.try_read().unwrap()));
                assert!(candidate.tools.functions.is_empty());
                assert!(candidate.tools.origins.is_empty());
                assert!(candidate.scoped_tools.is_empty());
                assert!(candidate.catalogue.models.is_empty());
                assert!(candidate.catalogue.providers.is_empty());
                assert_eq!(
                    candidate.fixed_text_exclusions(),
                    Some(policy.fallback_models.keys().cloned().collect())
                );
                prospective = lease(candidate);
                if let Some(candidate) = &prospective {
                    assert!(candidate.admit().is_err());
                }
                // Compare addresses only while the winning view is still owned.
                prepared = Some(std::ptr::from_ref(candidate));
                Ok(|| Ok(()))
            },
        )
        .unwrap();
        let current = registry.current();
        assert!(!Arc::ptr_eq(&old, &current));
        assert_eq!(prepared, Some(std::ptr::from_ref(&current.publication)));
        if let Some(prospective) = prospective {
            let live = lease(&current.publication).unwrap();
            assert!(live.same_generation(&prospective));
            assert!(prospective.admit().is_ok());
        }
        current
    };

    let first = publish(&empty);
    assert_eq!(first.resolved.order.len(), 0);
    assert!(first.resolved.strategies.is_empty());
    assert!(first.permits.is_empty());
    assert_eq!(
        first.publication.fixed_text_exclusions(),
        Some(BTreeSet::new())
    );
    let first_lease = lease(&first.publication).unwrap();
    let mut refused = None;
    let rejected = host.prepare_using(&[], Some(&empty), true, Selection::Current, |candidate| {
        refused = lease(candidate);
        Ok(|| Err("service refused publication".to_owned()))
    });
    assert_eq!(rejected.unwrap_err(), "service refused publication");
    assert!(Arc::ptr_eq(&first, &registry.current()));

    assert!(refused.unwrap().admit().is_err());
    assert!(first_lease.admit().is_ok());

    // Retention and equal resources do not make an earlier view current.
    let renewed = publish(&empty);
    assert_eq!(renewed.resolved, first.resolved);
    assert!(!Arc::ptr_eq(&first, &renewed));
    let renewed_lease = lease(&renewed.publication).unwrap();
    assert!(!first_lease.same_generation(&renewed_lease));
    assert!(first_lease.admit().is_err());
    let selected = publish(&CompositionPolicy {
        bundled: Some([owner.clone()].into()),
        ..Default::default()
    });
    assert_eq!(
        selected.resolved.order.as_slice(),
        std::slice::from_ref(&owner)
    );
    assert!(renewed_lease.admit().is_err());
    assert!(lease(&selected.publication).is_none());
    assert!(selected.permits.contains_key(owner.as_str()));
    assert_eq!(
        selected.publication.fixed_text_exclusions(),
        first.publication.fixed_text_exclusions()
    );
    let fallback = publish(&CompositionPolicy {
        fallback_models: [("root".into(), [("test".into(), vec!["alt".into()])].into())].into(),
        ..Default::default()
    });
    assert!(lease(&fallback.publication).is_none());
    assert_eq!(fallback.resolved, first.resolved);
    assert_eq!(
        fallback.publication.fixed_text_exclusions(),
        Some(["root".to_owned()].into())
    );
}

#[test]
fn empty_view_reservation_excludes_renew_and_selection_not_readers_or_noops() {
    let (host, owner) = packaged();
    let current = lease(&host.initial_publication()).unwrap();
    let reservation = current.admit().unwrap();
    let registry = host.registry.get().unwrap();
    let old = registry.current();
    assert!(
        lease(&host.initial_publication())
            .unwrap()
            .same_generation(&current)
    );
    assert!(host.transition.try_write().is_ok());
    assert!(registry.active.try_write().is_ok());

    // Same internal path as reconcile_installed without consulting the user's filesystem.
    let mut called = false;
    host.prepare_using(&[], None, false, Selection::Current, |_| {
        called = true;
        Ok(|| Ok(()))
    })
    .unwrap();
    assert!(!called);
    assert!(Arc::ptr_eq(&registry.current(), &old));
    let selected = CompositionPolicy {
        bundled: Some([owner].into()),
        ..Default::default()
    };
    for policy in [&CompositionPolicy::default(), &selected] {
        let mut prepared = false;
        let mut committed = false;
        let attempt = host.prepare_using(
            &[],
            Some(policy),
            true,
            Selection::Configured(policy.bundled.as_ref()),
            |next| {
                prepared = true;
                assert_eq!(lease(next).is_some(), policy.bundled.is_none());
                Ok(|| {
                    committed = true;
                    Ok(())
                })
            },
        );
        assert!(attempt.unwrap_err().contains("busy"));
        assert!(prepared && !committed);
        assert!(Arc::ptr_eq(&registry.current(), &old));
        assert!(current.active());
    }
    drop(reservation);
    host.prepare_using(
        &[],
        Some(&selected),
        true,
        Selection::Configured(selected.bundled.as_ref()),
        |_| Ok(|| Ok(())),
    )
    .unwrap();
    assert!(current.admit().is_err());
    assert!(lease(&host.initial_publication()).is_none());
}

#[test]
fn a_registry_without_any_residents_has_a_generation_but_no_implicit_owner() {
    let host = PluginHostAdapter::new();
    assert!(lease(&host.initial_publication()).is_none());
    host.try_install_plugins(Arc::new(Plugins::new()), &[], &CompositionPolicy::default())
        .unwrap();
    let empty = lease(&host.initial_publication()).unwrap();
    assert!(empty.admit().is_ok());
    assert!(host.registry.get().unwrap().current().permits.is_empty());
    drop(host);
    assert!(empty.admit().is_err());
}

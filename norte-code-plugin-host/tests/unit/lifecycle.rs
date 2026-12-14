//! Only in-process Rust fixtures and inert temporary bytes; no library is loaded.
use super::super::*;
use crate::plugins::Catalogue;
use crate::{CommandSpec, Plugin, WidgetDefinition};
use norte::{AnyFunction, ToolContext, ToolOutput};
use norte_code_wire::{
    SessionKey,
    catalog::Model,
    plugin_widgets::{WidgetId, WidgetView},
};
use std::path::PathBuf;

const NAME: &str = "resident-contract-fixture";
struct ResidentPlugin(Arc<Mutex<Option<PluginContext>>>);
impl Plugin for ResidentPlugin {
    fn name(&self) -> &'static str {
        NAME
    }
    fn tools(&self) -> Vec<Arc<dyn AnyFunction>> {
        vec![Arc::new(Echo(schemars::schema_for!(String)))]
    }
    fn set_context(&mut self, context: PluginContext) {
        *self.0.lock().unwrap() = Some(context);
    }
    fn catalogue(&self) -> Catalogue {
        Catalogue {
            providers: BTreeMap::from([(
                "fixture".to_string(),
                norte_code_wire::catalog::Provider::default(),
            )]),
            models: vec![Model {
                provider_id: "fixture".into(),
                id: "fixture".into(),
                ..Model::default()
            }],
        }
    }
    fn register_commands(&self, registry: &mut crate::CommandRegistry) {
        registry
            .register(
                NAME,
                CommandSpec {
                    name: CommandName::new("fixture-command").unwrap(),
                    description: "benign fixture".into(),
                    arguments: vec![],
                },
            )
            .unwrap();
    }
    fn execute_command(
        &self,
        _: &CommandName,
        _: &[String],
        _: Option<&PluginInvocation>,
    ) -> Result<CommandOutput, CommandExecutionError> {
        Ok(CommandOutput {
            message: "ok".into(),
        })
    }
    fn widgets(&self) -> Vec<WidgetDefinition> {
        vec![WidgetDefinition {
            id: WidgetId::new("fixture"),
            title: "fixture".into(),
        }]
    }
    fn widget(&self, _: &WidgetId, _: &PluginInvocation) -> Option<WidgetView> {
        Some(WidgetView {
            title: None,
            content: vec![],
        })
    }
}
#[derive(Debug)]
struct Echo(schemars::Schema);
#[async_trait::async_trait]
impl AnyFunction for Echo {
    fn name(&self) -> &'static str {
        "fixture"
    }
    fn description(&self) -> &'static str {
        "benign fixture"
    }
    fn parameters_schema(&self) -> &serde_json::Value {
        self.0.as_value()
    }
    async fn execute(&self, _: &ToolContext, _: &serde_json::Value) -> norte::Result<ToolOutput> {
        Ok(ToolOutput::text("ok"))
    }
}
fn widget_request() -> PluginWidgetRequest {
    PluginWidgetRequest {
        selection: PluginSelection {
            session: None,
            provider: None,
            model: None,
        },
        widgets: vec![WidgetKey {
            plugin: NAME.into(),
            widget: WidgetId::new("fixture"),
        }],
        after: None,
    }
}
struct Files(PathBuf);
impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
#[tokio::test]
async fn native_files_withdraw_all_surfaces_without_loading_or_resurrecting_old_handles() {
    let dir = Files(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    std::fs::create_dir(&dir.0).unwrap();
    let file = dir.0.join("other-filename.so");
    let off = dir.0.join("other-filename.so.disabled");
    std::fs::write(&file, b"not an executable").unwrap();
    crate::identity::remember(&file, NAME, crate::identity::digest(&file));
    let host = PluginHostAdapter::new();
    host.set_session_access(SessionAccess::new(
        |_| None,
        |_| SessionView::default(),
        |_, _| true,
    ));
    let context = host.context(NAME);
    let received = Arc::new(Mutex::new(Some(context.clone())));
    let mut plugins = Plugins::new();
    plugins.add(Box::new(ResidentPlugin(received.clone())));
    let widgets = plugins.widget_registrations();
    host.install_plugins(Arc::new(plugins), &widgets);
    let old = host.initial_publication();
    let old_tool = old.tools.functions[0].clone();
    let call = |tool: Arc<dyn AnyFunction>| async move {
        tool.execute(&ToolContext::new(), &serde_json::Value::Null)
            .await
    };
    assert!(call(old_tool.clone()).await.is_ok());
    assert!(context.request_steer(SessionKey::new("demo"), "hello".into()));
    assert_eq!(host.widgets(widget_request()).await.updates.len(), 1);
    assert!(host.execute_command("fixture-command", &[], None).is_ok());
    std::fs::rename(&file, &off).unwrap();
    assert!(
        host.reconcile_paths(std::slice::from_ref(&off), |_| Err("not published".into()))
            .is_err()
    );
    assert!(call(old_tool.clone()).await.is_ok());
    host.reconcile_paths(std::slice::from_ref(&off), |p| {
        assert!(
            p.catalogue.providers.is_empty()
                && p.catalogue.models.is_empty()
                && p.tools.functions.is_empty()
                && p.tools.origins.is_empty()
        );
        Ok(())
    })
    .unwrap();
    assert!(call(old_tool.clone()).await.is_err());
    assert!(!context.request_steer(SessionKey::new("demo"), "no".into()));
    assert_eq!(host.widgets(widget_request()).await.updates, []);
    assert!(host.execute_command("fixture-command", &[], None).is_err());
    std::fs::rename(&off, &file).unwrap();
    let fresh = host
        .reconcile_paths(std::slice::from_ref(&file), |p| {
            assert_eq!(p.catalogue.models.len(), 1);
            Ok(())
        })
        .unwrap();
    assert_eq!(fresh.restart_required, Vec::<String>::new());
    assert!(call(old_tool.clone()).await.is_err());
    let new_tool = host.initial_publication().tools.functions[0].clone();
    assert!(call(new_tool.clone()).await.is_ok());
    assert!(!context.request_steer(SessionKey::new("demo"), "no".into()));
    assert!(
        received
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .request_steer(SessionKey::new("demo"), "yes".into())
    );
    assert_eq!(host.widgets(widget_request()).await.updates.len(), 1);
    assert!(host.execute_command("fixture-command", &[], None).is_ok());
    std::fs::write(&file, b"different material").unwrap();
    let unseen = dir.0.join("new.so");
    let report = host
        .reconcile_paths(&[file.clone(), unseen], |_| Ok(()))
        .unwrap();
    assert_eq!(report.restart_required, ["new", "other-filename"]);
    assert!(call(new_tool).await.is_err());
    std::fs::write(&file, b"not an executable").unwrap();
    assert_eq!(
        host.reconcile_paths(&[file], |_| Ok(()))
            .unwrap()
            .restart_required,
        ["other-filename"]
    );
    assert!(host.initial_publication().tools.functions.is_empty());
}

#[test]
fn a_prepared_publication_identifies_one_view_not_an_execution_grant() {
    use super::Selection;
    use norte_code_wire::{PluginId, plugin_manifest::CompositionPolicy};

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
    let registry = host.registry.get().unwrap();
    let publish = |policy: &CompositionPolicy| {
        let old = registry.current();
        let mut prepared = None;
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
                // Compare addresses only while the winning view is still owned.
                prepared = Some(std::ptr::from_ref(candidate));
                Ok(|| Ok(()))
            },
        )
        .unwrap();
        let current = registry.current();
        assert!(!Arc::ptr_eq(&old, &current));
        assert_eq!(prepared, Some(std::ptr::from_ref(&current.publication)));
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
    let rejected = host.prepare_using(&[], Some(&empty), true, Selection::Current, |_| {
        Ok(|| Err("service refused publication".to_owned()))
    });
    assert_eq!(rejected.unwrap_err(), "service refused publication");
    assert!(Arc::ptr_eq(&first, &registry.current()));

    // Retention and equal resources do not make an earlier view current.
    let renewed = publish(&empty);
    assert_eq!(renewed.resolved, first.resolved);
    assert!(!Arc::ptr_eq(&first, &renewed));
    let selected = publish(&CompositionPolicy {
        bundled: Some([owner.clone()].into()),
        ..Default::default()
    });
    assert_eq!(
        selected.resolved.order.as_slice(),
        std::slice::from_ref(&owner)
    );
    assert!(selected.permits.contains_key(owner.as_str()));
    assert_eq!(
        selected.publication.fixed_text_exclusions(),
        first.publication.fixed_text_exclusions()
    );
    let fallback = publish(&CompositionPolicy {
        fallback_models: [("root".into(), [("test".into(), vec!["alt".into()])].into())].into(),
        ..Default::default()
    });
    assert_eq!(fallback.resolved, first.resolved);
    assert_eq!(
        fallback.publication.fixed_text_exclusions(),
        Some(["root".to_owned()].into())
    );
}

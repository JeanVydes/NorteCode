//! Model-facing adapters carry exactly one typed command. They cannot get a
//! Service, inspect the engine, or dispatch a different kind of child request.
use super::args::{
    AskDelegatorArgs, DeleteArgs, InspectArgs, ListArgs, MessageArgs, StopArgs, WaitArgs,
};
use crate::service::delegation::ports::{Slot, bind, connected};
use norte::{FnExecutor, ToolContext, ToolOutput};
use std::sync::Arc;

#[async_trait::async_trait]
pub(in crate::service) trait ChildCommand<A>: Send + Sync {
    async fn execute(self: Arc<Self>, context: &ToolContext, args: A) -> norte::Result<ToolOutput>;
}

pub(in crate::service) struct BoundChild<A> {
    slot: Slot<dyn ChildCommand<A>>,
}

impl<A> BoundChild<A> {
    pub(in crate::service) fn new(slot: Slot<dyn ChildCommand<A>>) -> Self {
        Self { slot }
    }
}

macro_rules! child_commands {
    ($($adapter:ident, $field:ident, $args:ty, $name:literal, $prompt:ident);+ $(;)?) => {
        #[derive(Default)]
        pub(in crate::service) struct Commands {
            $(pub(in crate::service) $field: Slot<dyn ChildCommand<$args>>,)+
        }
        impl Commands {
            pub(in crate::service) fn install<H>(&self, host: &Arc<H>)
            where H: $(ChildCommand<$args> +)+ 'static {
                $(bind(&self.$field, &(host.clone() as Arc<dyn ChildCommand<$args>>));)+
            }
        }
        $(
            pub(in crate::service) type $adapter = BoundChild<$args>;
            impl BoundChild<$args> {
                pub(in crate::service) fn into_declaration(self) -> norte::ToolDeclaration<$args> {
                    norte::ToolDeclaration::new($name, norte_code_prompts::$prompt, Arc::new(self))
                }
            }
            #[async_trait::async_trait]
            impl FnExecutor<$args, ToolOutput> for BoundChild<$args> {
                async fn call(&self, _: $args) -> norte::Result<ToolOutput> {
                    Ok(ToolOutput::error(concat!($name, " needs a session")))
                }
                async fn call_with_context(&self, context: &ToolContext, args: $args) -> norte::Result<ToolOutput> {
                    match connected(&self.slot) {
                        Some(command) => command.execute(context, args).await,
                        None => Ok(ToolOutput::error(concat!($name, " needs a client attached: runtime unavailable"))),
                    }
                }
            }
        )+
    };
}
child_commands! {
    InspectAgent,inspect,InspectArgs,"inspect_agent",TOOL_INSPECT_AGENT;
    ListAgents,list,ListArgs,"list_agents",TOOL_LIST_AGENTS;
    WaitAgent,wait,WaitArgs,"wait_agent",TOOL_WAIT_AGENT;
    AskDelegator,ask,AskDelegatorArgs,"ask_delegator",TOOL_ASK_DELEGATOR;
    MessageAgent,message,MessageArgs,"message_agent",TOOL_MESSAGE_AGENT;
    StopAgent,stop,StopArgs,"stop_agent",TOOL_STOP_AGENT;
    DeleteAgent,delete,DeleteArgs,"delete_agent",TOOL_DELETE_AGENT;
}

#[cfg(test)]
#[path = "../../../tests/unit/service/subagents/commands.rs"]
mod tests;

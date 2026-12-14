//! One bounded, text-only answer. Never expose a provisional observation
//! before its execution agrees with the correlated admission receipt.
use super::{
    ContentPart, Frame, Message, MessageAssembler, Observed, Processed, PromptError, Result,
};
use raep_types_v2::{
    Event, ExecutionId, ExecutionLifecycle, ExecutionObservation, ExecutionOutcome, MessageEvent,
    ToolCallId, ToolObservation,
};

pub(super) struct Answer {
    assembler: MessageAssembler,
    execution: Option<ExecutionId>,
    lifecycle: Option<ExecutionLifecycle>,
    message: Option<Observed<Message>>,
    open_message: bool,
    // Bounded by the exchange frame budget. Only identity and lifecycle are
    // retained; no approval, arguments, result or diagnostic is forwarded.
    tools: std::collections::BTreeMap<ToolCallId, bool>,
}

impl Answer {
    pub(super) fn new(assembler: MessageAssembler) -> Self {
        Self {
            assembler,
            execution: None,
            lifecycle: None,
            message: None,
            open_message: false,
            tools: std::collections::BTreeMap::new(),
        }
    }

    pub(super) fn bind(&mut self, execution: &ExecutionId) -> Result<()> {
        if self.execution.get_or_insert_with(|| execution.clone()) != execution {
            return Err(PromptError::OutcomeUnknown);
        }
        Ok(())
    }

    pub(super) fn apply(&mut self, item: &Processed) -> Result<()> {
        let Frame::Event(event) = &item.frame else {
            return Err(PromptError::OutcomeUnknown);
        };
        if self.settled() {
            return Err(PromptError::OutcomeUnknown);
        }
        let id = event
            .message
            .execution()
            .ok_or(PromptError::OutcomeUnknown)?;
        self.bind(id)?;
        match &event.message {
            Event::Execution(observed) => {
                if let ExecutionObservation::Lifecycle(state) = &observed.observation {
                    if self
                        .lifecycle
                        .as_ref()
                        .is_some_and(|current| !current.can_transition_to(state))
                    {
                        return Err(PromptError::OutcomeUnknown);
                    }
                    if matches!(state.outcome(), Some(ExecutionOutcome::Completed { .. }))
                        && (self.message.is_none() || self.tools.values().any(|settled| !settled))
                    {
                        return Err(PromptError::OutcomeUnknown);
                    }
                    self.lifecycle = Some(state.clone());
                }
            }
            Event::Tool(observed) if !self.open_message => match &observed.value {
                ToolObservation::Started(call) => {
                    if self.tools.insert(call.clone(), false).is_some() {
                        return Err(PromptError::OutcomeUnknown);
                    }
                    // Pre-tool text is not the answer to a completed tool loop.
                    self.message = None;
                }
                ToolObservation::Settled(result) => {
                    let Some(settled) = self.tools.get_mut(&result.id) else {
                        return Err(PromptError::OutcomeUnknown);
                    };
                    if std::mem::replace(settled, true) {
                        return Err(PromptError::OutcomeUnknown);
                    }
                }
                // A request is not an observation-only lifecycle transition.
                _ => return Err(PromptError::OutcomeUnknown),
            },
            Event::Message(observed) if self.message.is_none() => {
                if matches!(observed.value, MessageEvent::Opened(_))
                    && std::mem::replace(&mut self.open_message, true)
                {
                    return Err(PromptError::OutcomeUnknown);
                }
                if let MessageEvent::PartAdded(part) = &observed.value
                    && !matches!(part.part, ContentPart::Text(_))
                {
                    return Err(PromptError::OutcomeUnknown);
                }
            }
            _ => return Err(PromptError::OutcomeUnknown),
        }
        if let Some(message) = self
            .assembler
            .apply(item)
            .map_err(|_| PromptError::OutcomeUnknown)?
        {
            if &message.execution != id {
                return Err(PromptError::OutcomeUnknown);
            }
            self.open_message = false;
            self.message = Some(message);
        }
        Ok(())
    }

    pub(super) fn observed(&self) -> bool {
        self.execution.is_some()
    }

    pub(super) fn settled(&self) -> bool {
        self.lifecycle
            .as_ref()
            .is_some_and(ExecutionLifecycle::is_settled)
    }

    pub(super) fn finish(self) -> Result<Observed<Message>> {
        let Some(ExecutionLifecycle::Settled { outcome }) = self.lifecycle else {
            return Err(PromptError::OutcomeUnknown);
        };
        match outcome {
            ExecutionOutcome::Completed { .. } => self.message.ok_or(PromptError::OutcomeUnknown),
            ExecutionOutcome::Cancelled => Err(PromptError::Cancelled),
            ExecutionOutcome::Failed { code, .. } => Err(PromptError::Failed(code)),
        }
    }
}

//! Pure restrictions over registered tool identities, without user arguments or execution ports.
pub use norte::ToolName;

/// Host-attested origin and public function name. External code cannot impersonate a builtin.
#[derive(Clone, Copy)]
pub enum ToolOffer<'a> {
    /// A tool provided by the host.
    Builtin(&'a ToolName),
    /// A registered third-party or protocol function, not a claim derived from its name.
    External(&'a ToolName),
}

/// The separately authorized metadata surface consulted by this invocation.
#[derive(Clone, Copy)]
pub enum GateSurface {
    /// Names of registered tools and origin classes, never arguments.
    Tools,
    /// Declared tool names in skill metadata, never file paths or instruction bodies.
    Skills,
}

impl GateSurface {
    /// Capability required from both the effective profile and the gate manifest.
    #[must_use]
    pub const fn capability(self) -> crate::PluginCapability {
        match self {
            Self::Tools => crate::PluginCapability::RestrictTools,
            Self::Skills => crate::PluginCapability::RestrictSkills,
        }
    }
}

/// A gate may remove a tool; retaining it never grants permission to execute it.
pub trait ToolChoiceGate: Send + Sync {
    /// Applied before presenting a function and checked again before the actual effect.
    fn retain(&self, offer: ToolOffer<'_>) -> bool;
    /// Whether a skill with these declared tool requirements may be listed or opened.
    /// A skill's declarations are advisory and never give its content execution privileges.
    fn retain_skill(&self, _declared_tools: &[String]) -> bool {
        true
    }
}

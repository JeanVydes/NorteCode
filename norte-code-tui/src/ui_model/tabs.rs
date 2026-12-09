/// The tabs of the interface.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub(crate) enum Tab {
    /// The conversation.
    #[default]
    Chat,
    /// The sessions list.
    Sessions,
    /// The model catalogue.
    Models,
    /// The telemetry page.
    Telemetry,
    /// The settings page: host, agents, plugins and preferences.
    Settings,
}

impl Tab {
    /// Every tab, in display order.
    pub(crate) const ALL: [Self; 5] = [
        Self::Chat,
        Self::Sessions,
        Self::Models,
        Self::Telemetry,
        Self::Settings,
    ];

    /// The tab's position in display order.
    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Chat => 0,
            Self::Sessions => 1,
            Self::Models => 2,
            Self::Telemetry => 3,
            Self::Settings => 4,
        }
    }

    /// Whether this tab has two lists that Tab switches between.
    pub(crate) const fn is_list_tab(self) -> bool {
        matches!(self, Self::Telemetry | Self::Settings)
    }

    /// Cycle to the next tab.
    #[must_use]
    pub(crate) const fn next(self) -> Self {
        match self {
            Self::Chat => Self::Sessions,
            Self::Sessions => Self::Models,
            Self::Models => Self::Telemetry,
            Self::Telemetry => Self::Settings,
            Self::Settings => Self::Chat,
        }
    }

    /// Cycle to the previous tab.
    #[must_use]
    pub(crate) const fn previous(self) -> Self {
        match self {
            Self::Chat => Self::Settings,
            Self::Sessions => Self::Chat,
            Self::Models => Self::Sessions,
            Self::Telemetry => Self::Models,
            Self::Settings => Self::Telemetry,
        }
    }

    /// The label shown in the tab bar.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Chat => "Chat",
            Self::Sessions => "Sessions",
            Self::Models => "Models",
            Self::Telemetry => "Telemetry",
            Self::Settings => "Settings",
        }
    }

    /// A short label for narrow screens.
    pub(crate) const fn short_label(self) -> &'static str {
        match self {
            Self::Chat => "Chat",
            Self::Sessions => "Sess",
            Self::Models => "Models",
            Self::Telemetry => "Tele",
            Self::Settings => "Config",
        }
    }

    /// The tab for a digit, when one matches.
    pub(crate) const fn from_digit(digit: char) -> Option<Self> {
        match digit {
            '1' => Some(Self::Chat),
            '2' => Some(Self::Sessions),
            '3' => Some(Self::Models),
            '4' => Some(Self::Telemetry),
            '5' => Some(Self::Settings),
            _ => None,
        }
    }
}

//! Virtual geometry for the settings page.

/// Sections in their display order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SettingsSection {
    Host,
    Plugins,
    Preferences,
    Agents,
    Data,
}

impl SettingsSection {
    pub(crate) const ALL: [Self; 5] = [
        Self::Host,
        Self::Plugins,
        Self::Preferences,
        Self::Agents,
        Self::Data,
    ];
}

/// The vertical span of one section in the virtual page.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SectionRect {
    pub(crate) y: u16,
    pub(crate) height: u16,
}

/// Computed once per render and reused for click hit-testing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SettingsLayout {
    sections: [SectionRect; 5],
    pref_rows_y: u16,
    plugin_rows_y: u16,
    total_height: u16,
    label_width: u16,
    value_x: u16,
}

impl SettingsLayout {
    pub(crate) const MARGIN: u16 = 2;
    const GAP: u16 = 1;
    const TABLE_HEADER: u16 = 2;
    const PANEL_BORDER: u16 = 2;

    pub(crate) fn new(
        width: u16,
        hosts: usize,
        plugins: usize,
        agents: usize,
        preferences: usize,
        data_actions: usize,
    ) -> Self {
        let heights = SettingsSection::ALL.map(|section| match section {
            SettingsSection::Host => 1_u16
                .saturating_add(Self::PANEL_BORDER)
                .saturating_add(Self::TABLE_HEADER)
                .saturating_add(rows(hosts)),
            SettingsSection::Plugins => 1_u16
                .saturating_add(Self::TABLE_HEADER)
                .saturating_add(rows(plugins)),
            SettingsSection::Preferences => 1_u16.saturating_add(rows(preferences)),
            SettingsSection::Agents => 1_u16
                .saturating_add(Self::PANEL_BORDER)
                .saturating_add(Self::TABLE_HEADER)
                .saturating_add(rows(agents)),
            SettingsSection::Data => 1_u16.saturating_add(rows(data_actions)),
        });
        let mut y = 0u16;
        let sections = heights.map(|height| {
            let rect = SectionRect { y, height };
            y = y.saturating_add(height).saturating_add(Self::GAP);
            rect
        });
        let [_, plugins, prefs, _, _] = sections;
        let content = width.saturating_sub(Self::MARGIN.saturating_mul(2));
        let label_width = if content >= 22 {
            (content / 3).clamp(14, 24)
        } else {
            content.saturating_sub(8)
        };
        let value_x = Self::MARGIN.saturating_add(label_width).saturating_add(2);
        Self {
            sections,
            pref_rows_y: prefs.y.saturating_add(1),
            plugin_rows_y: plugins
                .y
                .saturating_add(1)
                .saturating_add(Self::TABLE_HEADER),
            total_height: y.saturating_add(Self::MARGIN),
            label_width,
            value_x,
        }
    }

    pub(crate) fn section(&self, section: SettingsSection) -> SectionRect {
        let [host, plugins, prefs, agents, data] = self.sections;
        match section {
            SettingsSection::Host => host,
            SettingsSection::Plugins => plugins,
            SettingsSection::Preferences => prefs,
            SettingsSection::Agents => agents,
            SettingsSection::Data => data,
        }
    }

    pub(crate) fn total_height(&self) -> u16 {
        self.total_height
    }

    pub(crate) fn label_width(&self) -> u16 {
        self.label_width
    }

    pub(crate) fn value_x(&self) -> u16 {
        self.value_x
    }

    pub(crate) fn preference_rows_y(&self) -> u16 {
        self.pref_rows_y
    }

    pub(crate) fn plugin_rows_y(&self) -> u16 {
        self.plugin_rows_y
    }

    pub(crate) fn preference_row(&self, row: u16) -> Option<usize> {
        let section = self.section(SettingsSection::Preferences);
        let offset = row.checked_sub(self.pref_rows_y)?;
        (usize::from(offset) < usize::from(section.height.saturating_sub(1)))
            .then_some(usize::from(offset))
    }

    pub(crate) fn plugin_row(&self, row: u16) -> Option<usize> {
        let section = self.section(SettingsSection::Plugins);
        let offset = row.checked_sub(self.plugin_rows_y)?;
        (usize::from(offset) < usize::from(section.height.saturating_sub(3)))
            .then_some(usize::from(offset))
    }
}

fn rows(len: usize) -> u16 {
    u16::try_from(len).unwrap_or(u16::MAX)
}

#[cfg(test)]
#[path = "../../tests/unit/ui/settings_layout.rs"]
mod tests;

pub(super) fn tool_output_label(expanded: bool) -> &'static str {
    if expanded {
        "expanded by default"
    } else {
        "collapsed by default"
    }
}

pub(super) fn tool_verbosity_label(grouped: bool) -> &'static str {
    if grouped { "grouped" } else { "standard" }
}

pub(super) fn dot_size_label(size: u8) -> &'static str {
    match size {
        0 => "small",
        2.. => "large",
        _ => "medium",
    }
}

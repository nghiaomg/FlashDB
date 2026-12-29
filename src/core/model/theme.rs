//! The colour themes offered in Settings. Each is a handful of colours; the
//! toolkit works out the rest of the theme from them.

/// One theme's colours, as `#rrggbb`.
pub struct Palette {
    pub id: &'static str,
    pub dark: bool,
    pub background: &'static str,
    pub sidebar: &'static str,
    pub foreground: &'static str,
    pub muted: &'static str,
    pub border: &'static str,
    pub primary: &'static str,
    pub primary_foreground: &'static str,
    /// The highlight of a selected row or a pressed control.
    pub selected: &'static str,
    pub success: &'static str,
    pub warning: &'static str,
    pub danger: &'static str,
}

/// The toolkit's own light and dark themes, kept exactly as they ship.
pub const LIGHT: &str = "light";
pub const DARK: &str = "dark";

/// Used when the saved choice is unknown.
pub const DEFAULT: &str = LIGHT;

/// Approximates the two original themes, for their previews only.
pub const LIGHT_PREVIEW: Palette = Palette {
    id: LIGHT,
    dark: false,
    background: "#ffffff",
    sidebar: "#f5f5f5",
    foreground: "#0a0a0a",
    muted: "#737373",
    border: "#e5e5e5",
    primary: "#171717",
    primary_foreground: "#fafafa",
    selected: "#ebebeb",
    success: "#16a34a",
    warning: "#d97706",
    danger: "#dc2626",
};

pub const DARK_PREVIEW: Palette = Palette {
    id: DARK,
    dark: true,
    background: "#0a0a0a",
    sidebar: "#171717",
    foreground: "#fafafa",
    muted: "#a3a3a3",
    border: "#262626",
    primary: "#fafafa",
    primary_foreground: "#171717",
    selected: "#262626",
    success: "#22c55e",
    warning: "#f59e0b",
    danger: "#ef4444",
};

/// The twelve themes added to the two originals.
pub const THEMES: [Palette; 12] = [
    Palette {
        id: "ocean",
        dark: true,
        background: "#0b1a2b",
        sidebar: "#0e2238",
        foreground: "#e6f0fa",
        muted: "#8aa3bd",
        border: "#1f3550",
        primary: "#38bdf8",
        primary_foreground: "#04121f",
        selected: "#163049",
        success: "#34d399",
        warning: "#fbbf24",
        danger: "#f87171",
    },
    Palette {
        id: "forest",
        dark: true,
        background: "#0c1a14",
        sidebar: "#10231b",
        foreground: "#e3f5ec",
        muted: "#8fb3a2",
        border: "#1f3a2e",
        primary: "#4ade80",
        primary_foreground: "#052e16",
        selected: "#183a2c",
        success: "#4ade80",
        warning: "#facc15",
        danger: "#fb7185",
    },
    Palette {
        id: "amber",
        dark: true,
        background: "#1a1410",
        sidebar: "#211a14",
        foreground: "#f7ede2",
        muted: "#b09a84",
        border: "#3a2e24",
        primary: "#f59e0b",
        primary_foreground: "#1c1202",
        selected: "#3a2c1c",
        success: "#84cc16",
        warning: "#fbbf24",
        danger: "#f87171",
    },
    Palette {
        id: "graphite",
        dark: true,
        background: "#18181b",
        sidebar: "#1f1f23",
        foreground: "#f4f4f5",
        muted: "#a1a1aa",
        border: "#2e2e33",
        primary: "#818cf8",
        primary_foreground: "#111127",
        selected: "#2b2b33",
        success: "#4ade80",
        warning: "#fcd34d",
        danger: "#f87171",
    },
    Palette {
        id: "midnight",
        dark: true,
        background: "#120f1f",
        sidebar: "#181429",
        foreground: "#ece9fb",
        muted: "#9d96c2",
        border: "#2b2545",
        primary: "#c084fc",
        primary_foreground: "#1e0b33",
        selected: "#2a2146",
        success: "#34d399",
        warning: "#fbbf24",
        danger: "#fb7185",
    },
    Palette {
        id: "cherry",
        dark: true,
        background: "#1a0d10",
        sidebar: "#220f14",
        foreground: "#fbe9ec",
        muted: "#c49aa3",
        border: "#3d1f27",
        primary: "#f43f5e",
        primary_foreground: "#2a0309",
        selected: "#3b1820",
        success: "#4ade80",
        warning: "#fbbf24",
        danger: "#ff6b6b",
    },
    Palette {
        id: "sunset",
        dark: false,
        background: "#fffaf5",
        sidebar: "#fdf1e6",
        foreground: "#2a1a10",
        muted: "#806251",
        border: "#ecd9c8",
        primary: "#c94c0a",
        primary_foreground: "#ffffff",
        selected: "#fde3cc",
        success: "#15803d",
        warning: "#b45309",
        danger: "#b91c1c",
    },
    Palette {
        id: "rose",
        dark: false,
        background: "#fff7fa",
        sidebar: "#fcebf1",
        foreground: "#2b1220",
        muted: "#7f5568",
        border: "#f0d3de",
        primary: "#db2777",
        primary_foreground: "#ffffff",
        selected: "#fbd5e3",
        success: "#15803d",
        warning: "#b45309",
        danger: "#be123c",
    },
    Palette {
        id: "lavender",
        dark: false,
        background: "#faf8ff",
        sidebar: "#f1edfc",
        foreground: "#1f1a33",
        muted: "#685e87",
        border: "#e0d9f2",
        primary: "#7c3aed",
        primary_foreground: "#ffffff",
        selected: "#e6dcfb",
        success: "#15803d",
        warning: "#b45309",
        danger: "#be123c",
    },
    Palette {
        id: "mint",
        dark: false,
        background: "#f5fdf9",
        sidebar: "#e9f8f1",
        foreground: "#10251c",
        muted: "#517163",
        border: "#cfe8db",
        primary: "#0d8661",
        primary_foreground: "#ffffff",
        selected: "#d3f2e4",
        success: "#15803d",
        warning: "#b45309",
        danger: "#b91c1c",
    },
    Palette {
        id: "paper",
        dark: false,
        background: "#fbf6ea",
        sidebar: "#f3ecd9",
        foreground: "#2d2618",
        muted: "#6d6149",
        border: "#e2d6b8",
        primary: "#8a5a14",
        primary_foreground: "#fffaf0",
        selected: "#ebdfc2",
        success: "#3f6212",
        warning: "#a16207",
        danger: "#9f1239",
    },
    Palette {
        id: "sky",
        dark: false,
        background: "#f7fbff",
        sidebar: "#eaf4fd",
        foreground: "#0f2a40",
        muted: "#4a6b83",
        border: "#cfe3f3",
        primary: "#027cbb",
        primary_foreground: "#ffffff",
        selected: "#d4eafb",
        success: "#15803d",
        warning: "#b45309",
        danger: "#b91c1c",
    },
];

/// Every choice, the two originals first.
pub fn choices() -> impl Iterator<Item = &'static str> {
    [LIGHT, DARK]
        .into_iter()
        .chain(THEMES.iter().map(|palette| palette.id))
}

/// The colours of a theme's own palette; the two originals have none.
pub fn palette(id: &str) -> Option<&'static Palette> {
    THEMES.iter().find(|palette| palette.id == id)
}

pub fn is_dark(id: &str) -> bool {
    match id {
        DARK => true,
        LIGHT => false,
        _ => palette(id).is_some_and(|palette| palette.dark),
    }
}

/// The colours a preview draws, for any choice.
pub fn preview(id: &str) -> &'static Palette {
    match id {
        DARK => &DARK_PREVIEW,
        LIGHT => &LIGHT_PREVIEW,
        _ => palette(id).unwrap_or(&LIGHT_PREVIEW),
    }
}

/// A saved choice that no longer exists falls back to the default.
pub fn known(id: &str) -> &str {
    if choices().any(|choice| choice == id) {
        id
    } else {
        DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_hex(value: &str) -> bool {
        value.len() == 7
            && value.starts_with('#')
            && value[1..].chars().all(|digit| digit.is_ascii_hexdigit())
    }

    #[test]
    fn there_are_fourteen_distinct_choices_with_valid_colours() {
        let ids: Vec<_> = choices().collect();
        assert_eq!(ids.len(), 14);
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 14, "{ids:?}");
        for palette in THEMES.iter().chain([&LIGHT_PREVIEW, &DARK_PREVIEW]) {
            for colour in [
                palette.background,
                palette.sidebar,
                palette.foreground,
                palette.muted,
                palette.border,
                palette.primary,
                palette.primary_foreground,
                palette.selected,
                palette.success,
                palette.warning,
                palette.danger,
            ] {
                assert!(is_hex(colour), "{} has {colour}", palette.id);
            }
        }
    }

    #[test]
    fn unknown_choices_fall_back_to_the_default() {
        assert_eq!(known("ocean"), "ocean");
        assert_eq!(known("dracula"), DEFAULT);
        assert!(is_dark("midnight") && !is_dark("sunset") && is_dark(DARK));
    }
}

//! Semantic color palettes for the app's Liquid Glass themes.
//!
//! All themed chrome, accents, inks, glass tints, and canvas backdrops resolve
//! through `ThemeId` and `Palette`, so switching themes updates the UI without
//! touching semantic content colors (file-type badges, syntax highlighting,
//! PDF annotations, or 3D map unit colors).
#![allow(dead_code)]
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_app_kit::NSColor;
use objc2_foundation::NSString;
use std::cell::Cell;

pub type Rgb = [f64; 3];
pub type Rgba = [f64; 4];

const DEFAULTS_KEY: &str = "StologyTheme";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeId {
    #[default]
    Lavender,
    Gray,
    Green,
    Blue,
    Rose,
    Amber,
}

impl ThemeId {
    pub const ALL: [ThemeId; 6] = [
        ThemeId::Lavender,
        ThemeId::Gray,
        ThemeId::Green,
        ThemeId::Blue,
        ThemeId::Rose,
        ThemeId::Amber,
    ];

    pub fn key(self) -> &'static str {
        match self {
            ThemeId::Lavender => "lavender",
            ThemeId::Gray => "gray",
            ThemeId::Green => "green",
            ThemeId::Blue => "blue",
            ThemeId::Rose => "rose",
            ThemeId::Amber => "amber",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "lavender" => Some(ThemeId::Lavender),
            "gray" | "grey" | "silver" => Some(ThemeId::Gray),
            "green" => Some(ThemeId::Green),
            "blue" => Some(ThemeId::Blue),
            "rose" => Some(ThemeId::Rose),
            "amber" | "sand" => Some(ThemeId::Amber),
            _ => None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            ThemeId::Lavender => "라벤더",
            ThemeId::Gray => "그레이",
            ThemeId::Green => "그린",
            ThemeId::Blue => "블루",
            ThemeId::Rose => "로즈",
            ThemeId::Amber => "앰버",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            ThemeId::Lavender => "은은한 연보라 유리와 인디고 강조",
            ThemeId::Gray => "깊은 실버 유리와 그라파이트 강조",
            ThemeId::Green => "맑은 세이지 유리와 포레스트 그린 강조",
            ThemeId::Blue => "시원한 미스트 블루 유리와 코발트 강조",
            ThemeId::Rose => "부드러운 로즈 쿼츠 유리와 버건디 강조",
            ThemeId::Amber => "따뜻한 샴페인 샌드 유리와 브론즈 강조",
        }
    }

    pub fn palette(self) -> &'static Palette {
        match self {
            ThemeId::Lavender => &LAVENDER,
            ThemeId::Gray => &GRAY,
            ThemeId::Green => &GREEN,
            ThemeId::Blue => &BLUE,
            ThemeId::Rose => &ROSE,
            ThemeId::Amber => &AMBER,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    // Window & Canvas backdrop (Liquid Glass refraction surface)
    pub window_bg: Rgb,
    pub canvas_bg: Rgb,
    pub canvas_gradient: [Rgb; 3],

    // Liquid Glass panels & opaque document sheet
    pub panel_base: Rgba,
    pub panel_tint: Rgba,
    pub document_border: Rgba,
    pub shadow_ink: Rgb,
    pub lift_shadow_ink: Rgb,

    // Brand & interactive accents
    pub accent: Rgb,
    pub accent_deep: Rgb,
    pub accent_vivid: Rgb,
    pub accent_glow: Rgb,
    pub accent_medium: Rgb,
    pub accent_muted: Rgb,

    // Liquid Glass control capsules
    pub glass_selected_tint: Rgba,
    pub glass_primary_tint: Rgba,

    // Selection highlights & active bars
    pub selection_border: Rgba,
    pub selection_glow: Rgb,
    pub selection_grad_mid: Rgba,
    pub selection_grad_bottom: Rgba,
    pub selection_bottom_sheen: Rgba,
    pub soft_selection_shadow: Rgb,
    pub document_selection_wash: Rgba,

    // Dividers & hairlines
    pub divider: Rgb,
    pub soft_divider: Rgb,
    pub card_border: Rgb,
    pub card_soft_bg: Rgb,
    pub chip_soft_bg: Rgb,
    pub placeholder_fill: Rgb,
    pub hairline: Rgb,

    // Typography & neutral inks
    pub ink_editor: Rgb,
    pub ink_primary: Rgb,
    pub ink_row: Rgb,
    pub ink_button: Rgb,
    pub ink_tab_selected: Rgb,
    pub ink_tab_unselected: Rgb,
    pub ink_pill: Rgb,
    pub ink_secondary: Rgb,
    pub ink_muted: Rgb,
    pub ink_disabled_send: Rgba,

    // Chat chrome & bubbles
    pub chat_user_bubble: Rgba,
    pub chat_chip_tint: Rgb,

    // Editor, Browser & Table surfaces
    pub editor_code_bg: Rgb,
    pub editor_quote_bar: Rgb,
    pub table_cell_selected: Rgb,
    pub table_cell_header: Rgb,
    pub table_cell_body: Rgb,
    pub browser_bar_bg: Rgb,
    pub browser_hover_bg: Rgb,
    pub table_handle_stops: [Rgb; 3],

    // Sidebar hide/reveal edge cues
    pub sidebar_hide_stops: [Rgba; 3],
    pub sidebar_hide_arrow: Rgb,
    pub sidebar_reveal_edge: Rgb,
    pub sidebar_reveal_ink: Rgb,

    // 3D knowledge map background (Metal clear color)
    pub graph_bg: [f64; 4],

    // Chat WKWebView CSS hex colors
    pub css_ink: &'static str,
    pub css_muted: &'static str,
    pub css_quote_border: &'static str,
    pub css_code_bg: &'static str,
    pub css_code_inline_bg: &'static str,
    pub css_code_lang: &'static str,
    pub css_border: &'static str,
    pub css_th_bg: &'static str,
    pub css_accent: &'static str,
    pub css_accent_hover: &'static str,
    pub css_diagram_bg: &'static str,
    pub css_copy_ink: &'static str,
    pub css_copy_border: &'static str,
    pub css_error_bg: &'static str,
}

pub const LAVENDER: Palette = Palette {
    window_bg: [0.925, 0.940, 0.985],
    canvas_bg: [0.910, 0.930, 0.980],
    canvas_gradient: [
        [0.900, 0.920, 0.985],
        [0.965, 0.972, 0.995],
        [0.880, 0.910, 0.970],
    ],

    panel_base: [0.78, 0.73, 0.97, 0.05],
    panel_tint: [0.70, 0.64, 0.95, 0.11],
    document_border: [0.75, 0.79, 0.89, 0.60],
    shadow_ink: [0.15, 0.18, 0.36],
    lift_shadow_ink: [0.157, 0.173, 0.353],

    accent: [79. / 255., 70. / 255., 229. / 255.],
    accent_deep: [0.26, 0.22, 0.78],
    accent_vivid: [0.373, 0.357, 0.933],
    accent_glow: [0.31, 0.275, 0.898],
    accent_medium: [138. / 255., 123. / 255., 223. / 255.],
    accent_muted: [0.31, 0.275, 0.75],

    glass_selected_tint: [0.39, 0.40, 0.95, 0.16],
    glass_primary_tint: [0.33, 0.29, 0.92, 0.82],

    selection_border: [0.50, 0.47, 0.99, 0.55],
    selection_glow: [0.40, 0.36, 0.98],
    selection_grad_mid: [0.86, 0.86, 1.0, 0.40],
    selection_grad_bottom: [0.52, 0.49, 0.99, 0.26],
    selection_bottom_sheen: [0.45, 0.42, 0.99, 0.45],
    soft_selection_shadow: [110. / 255., 90. / 255., 220. / 255.],
    document_selection_wash: [0.42, 0.38, 0.98, 0.09],

    divider: [0.55, 0.57, 0.92],
    soft_divider: [0.357, 0.357, 0.839],
    card_border: [0.83, 0.82, 0.92],
    card_soft_bg: [0.93, 0.92, 0.99],
    chip_soft_bg: [0.95, 0.95, 0.98],
    placeholder_fill: [0.89, 0.88, 0.92],
    hairline: [0.78, 0.80, 0.90],

    ink_editor: [0.09, 0.094, 0.149],
    ink_primary: [0.137, 0.145, 0.239],
    ink_row: [0.16, 0.17, 0.27],
    ink_button: [0.17, 0.19, 0.31],
    ink_tab_selected: [0.114, 0.114, 0.169],
    ink_tab_unselected: [0.235, 0.235, 0.322],
    ink_pill: [0.247, 0.259, 0.408],
    ink_secondary: [0.36, 0.38, 0.52],
    ink_muted: [0.40, 0.42, 0.52],
    ink_disabled_send: [0.431, 0.439, 0.549, 0.24],

    chat_user_bubble: [0.69, 0.776, 1.0, 0.46],
    chat_chip_tint: [0.431, 0.420, 0.616],

    editor_code_bg: [0.957, 0.961, 0.980],
    editor_quote_bar: [0.48, 0.49, 0.54],
    table_cell_selected: [0.80, 0.84, 1.0],
    table_cell_header: [0.91, 0.92, 0.99],
    table_cell_body: [0.97, 0.975, 0.99],
    browser_bar_bg: [0.945, 0.948, 0.972],
    browser_hover_bg: [0.84, 0.85, 0.915],
    table_handle_stops: [
        [126. / 255., 136. / 255., 240. / 255.],
        [150. / 255., 140. / 255., 238. / 255.],
        [176. / 255., 148. / 255., 240. / 255.],
    ],

    sidebar_hide_stops: [
        [233. / 255., 225. / 255., 1.0, 0.16],
        [206. / 255., 190. / 255., 247. / 255., 0.46],
        [170. / 255., 148. / 255., 226. / 255., 0.72],
    ],
    sidebar_hide_arrow: [103. / 255., 79. / 255., 157. / 255.],
    sidebar_reveal_edge: [0.63, 0.59, 0.88],
    sidebar_reveal_ink: [0.39, 0.34, 0.68],

    graph_bg: [0.972, 0.978, 0.992, 1.0],

    css_ink: "#252735",
    css_muted: "#626274",
    css_quote_border: "#a6a3d7",
    css_code_bg: "#eeeef5",
    css_code_inline_bg: "#ececf4",
    css_code_lang: "#7b7a92",
    css_border: "#d8d8e6",
    css_th_bg: "#eeeef6",
    css_accent: "#5554a0",
    css_accent_hover: "#3f3e6e",
    css_diagram_bg: "#f7f7fc",
    css_copy_ink: "#6d6c86",
    css_copy_border: "#d6d6e4",
    css_error_bg: "#f8f8fc",
};

pub const GRAY: Palette = Palette {
    window_bg: [0.855, 0.862, 0.875],
    canvas_bg: [0.835, 0.842, 0.858],
    canvas_gradient: [
        [0.812, 0.822, 0.840],
        [0.902, 0.908, 0.918],
        [0.780, 0.790, 0.812],
    ],

    panel_base: [0.52, 0.54, 0.58, 0.12],
    panel_tint: [0.46, 0.48, 0.53, 0.18],
    document_border: [0.64, 0.66, 0.70, 0.68],
    shadow_ink: [0.09, 0.10, 0.13],
    lift_shadow_ink: [0.10, 0.11, 0.14],

    accent: [0.20, 0.22, 0.27],
    accent_deep: [0.14, 0.16, 0.20],
    accent_vivid: [0.23, 0.25, 0.30],
    accent_glow: [0.18, 0.20, 0.25],
    accent_medium: [0.35, 0.37, 0.43],
    accent_muted: [0.22, 0.24, 0.29],

    glass_selected_tint: [0.26, 0.28, 0.34, 0.18],
    glass_primary_tint: [0.19, 0.21, 0.26, 0.88],

    selection_border: [0.38, 0.40, 0.46, 0.56],
    selection_glow: [0.24, 0.26, 0.32],
    selection_grad_mid: [0.82, 0.84, 0.87, 0.46],
    selection_grad_bottom: [0.46, 0.48, 0.54, 0.28],
    selection_bottom_sheen: [0.34, 0.36, 0.42, 0.44],
    soft_selection_shadow: [0.20, 0.22, 0.28],
    document_selection_wash: [0.22, 0.24, 0.30, 0.11],

    divider: [0.46, 0.48, 0.54],
    soft_divider: [0.32, 0.34, 0.40],
    card_border: [0.74, 0.76, 0.80],
    card_soft_bg: [0.918, 0.924, 0.936],
    chip_soft_bg: [0.930, 0.935, 0.945],
    placeholder_fill: [0.84, 0.85, 0.87],
    hairline: [0.72, 0.74, 0.78],

    ink_editor: [0.10, 0.105, 0.118],
    ink_primary: [0.12, 0.125, 0.145],
    ink_row: [0.14, 0.15, 0.175],
    ink_button: [0.15, 0.16, 0.19],
    ink_tab_selected: [0.10, 0.105, 0.12],
    ink_tab_unselected: [0.22, 0.23, 0.26],
    ink_pill: [0.20, 0.21, 0.25],
    ink_secondary: [0.34, 0.36, 0.41],
    ink_muted: [0.38, 0.40, 0.45],
    ink_disabled_send: [0.38, 0.40, 0.45, 0.28],

    chat_user_bubble: [0.66, 0.69, 0.75, 0.50],
    chat_chip_tint: [0.34, 0.36, 0.41],

    editor_code_bg: [0.942, 0.946, 0.954],
    editor_quote_bar: [0.42, 0.44, 0.48],
    table_cell_selected: [0.78, 0.80, 0.85],
    table_cell_header: [0.895, 0.902, 0.916],
    table_cell_body: [0.962, 0.965, 0.972],
    browser_bar_bg: [0.916, 0.922, 0.934],
    browser_hover_bg: [0.80, 0.82, 0.85],
    table_handle_stops: [
        [108. / 255., 114. / 255., 128. / 255.],
        [124. / 255., 130. / 255., 144. / 255.],
        [142. / 255., 148. / 255., 162. / 255.],
    ],

    sidebar_hide_stops: [
        [0.80, 0.82, 0.85, 0.22],
        [0.66, 0.68, 0.73, 0.52],
        [0.50, 0.53, 0.59, 0.76],
    ],
    sidebar_hide_arrow: [0.24, 0.26, 0.31],
    sidebar_reveal_edge: [0.46, 0.48, 0.54],
    sidebar_reveal_ink: [0.22, 0.24, 0.30],

    graph_bg: [0.935, 0.939, 0.946, 1.0],

    css_ink: "#1f2126",
    css_muted: "#535760",
    css_quote_border: "#9298a5",
    css_code_bg: "#e7e9ee",
    css_code_inline_bg: "#e4e6ec",
    css_code_lang: "#646974",
    css_border: "#cdd0d8",
    css_th_bg: "#e6e8ee",
    css_accent: "#333845",
    css_accent_hover: "#1e2129",
    css_diagram_bg: "#f0f2f6",
    css_copy_ink: "#595e68",
    css_copy_border: "#c8cbd4",
    css_error_bg: "#f2f3f6",
};

pub const GREEN: Palette = Palette {
    window_bg: [0.924, 0.956, 0.938],
    canvas_bg: [0.912, 0.948, 0.928],
    canvas_gradient: [
        [0.896, 0.942, 0.916],
        [0.964, 0.984, 0.972],
        [0.874, 0.928, 0.898],
    ],

    panel_base: [0.68, 0.86, 0.76, 0.055],
    panel_tint: [0.58, 0.80, 0.68, 0.11],
    document_border: [0.72, 0.82, 0.76, 0.60],
    shadow_ink: [0.11, 0.24, 0.18],
    lift_shadow_ink: [0.115, 0.235, 0.180],

    accent: [0.125, 0.490, 0.345],
    accent_deep: [0.090, 0.380, 0.265],
    accent_vivid: [0.145, 0.540, 0.385],
    accent_glow: [0.110, 0.450, 0.320],
    accent_medium: [0.240, 0.610, 0.455],
    accent_muted: [0.135, 0.440, 0.320],

    glass_selected_tint: [0.16, 0.55, 0.40, 0.15],
    glass_primary_tint: [0.12, 0.48, 0.34, 0.84],

    selection_border: [0.24, 0.62, 0.47, 0.52],
    selection_glow: [0.14, 0.52, 0.37],
    selection_grad_mid: [0.84, 0.94, 0.89, 0.40],
    selection_grad_bottom: [0.28, 0.66, 0.50, 0.24],
    selection_bottom_sheen: [0.20, 0.58, 0.43, 0.42],
    soft_selection_shadow: [0.14, 0.46, 0.33],
    document_selection_wash: [0.14, 0.52, 0.37, 0.09],

    divider: [0.42, 0.66, 0.55],
    soft_divider: [0.22, 0.52, 0.40],
    card_border: [0.79, 0.88, 0.83],
    card_soft_bg: [0.915, 0.968, 0.938],
    chip_soft_bg: [0.940, 0.974, 0.954],
    placeholder_fill: [0.86, 0.92, 0.885],
    hairline: [0.74, 0.84, 0.78],

    ink_editor: [0.085, 0.130, 0.110],
    ink_primary: [0.115, 0.185, 0.155],
    ink_row: [0.13, 0.21, 0.17],
    ink_button: [0.14, 0.23, 0.19],
    ink_tab_selected: [0.095, 0.155, 0.125],
    ink_tab_unselected: [0.21, 0.31, 0.26],
    ink_pill: [0.19, 0.33, 0.26],
    ink_secondary: [0.30, 0.44, 0.37],
    ink_muted: [0.34, 0.46, 0.40],
    ink_disabled_send: [0.38, 0.48, 0.43, 0.24],

    chat_user_bubble: [0.66, 0.88, 0.76, 0.46],
    chat_chip_tint: [0.26, 0.48, 0.38],

    editor_code_bg: [0.948, 0.972, 0.958],
    editor_quote_bar: [0.42, 0.54, 0.48],
    table_cell_selected: [0.76, 0.92, 0.84],
    table_cell_header: [0.905, 0.958, 0.928],
    table_cell_body: [0.964, 0.982, 0.972],
    browser_bar_bg: [0.936, 0.964, 0.948],
    browser_hover_bg: [0.82, 0.89, 0.85],
    table_handle_stops: [
        [84. / 255., 176. / 255., 136. / 255.],
        [102. / 255., 186. / 255., 148. / 255.],
        [122. / 255., 196. / 255., 162. / 255.],
    ],

    sidebar_hide_stops: [
        [0.86, 0.95, 0.90, 0.16],
        [0.72, 0.89, 0.80, 0.46],
        [0.54, 0.79, 0.66, 0.72],
    ],
    sidebar_hide_arrow: [0.18, 0.46, 0.34],
    sidebar_reveal_edge: [0.44, 0.72, 0.58],
    sidebar_reveal_ink: [0.16, 0.46, 0.34],

    graph_bg: [0.964, 0.984, 0.973, 1.0],

    css_ink: "#1c2b23",
    css_muted: "#4d6658",
    css_quote_border: "#85bfa3",
    css_code_bg: "#ebf3ee",
    css_code_inline_bg: "#e7f1eb",
    css_code_lang: "#5e7d6c",
    css_border: "#cde0d5",
    css_th_bg: "#eaf3ee",
    css_accent: "#207a57",
    css_accent_hover: "#14563c",
    css_diagram_bg: "#f3faf6",
    css_copy_ink: "#567363",
    css_copy_border: "#c8ddd1",
    css_error_bg: "#f4faf6",
};

pub const BLUE: Palette = Palette {
    window_bg: [0.905, 0.942, 0.985],
    canvas_bg: [0.890, 0.932, 0.980],
    canvas_gradient: [
        [0.868, 0.920, 0.982],
        [0.955, 0.976, 0.996],
        [0.842, 0.904, 0.972],
    ],

    panel_base: [0.62, 0.78, 0.96, 0.065],
    panel_tint: [0.52, 0.72, 0.95, 0.12],
    document_border: [0.70, 0.80, 0.91, 0.62],
    shadow_ink: [0.10, 0.19, 0.34],
    lift_shadow_ink: [0.11, 0.20, 0.35],

    accent: [0.12, 0.40, 0.84],
    accent_deep: [0.08, 0.30, 0.68],
    accent_vivid: [0.15, 0.46, 0.92],
    accent_glow: [0.10, 0.36, 0.80],
    accent_medium: [0.28, 0.56, 0.90],
    accent_muted: [0.14, 0.36, 0.70],

    glass_selected_tint: [0.18, 0.48, 0.92, 0.15],
    glass_primary_tint: [0.12, 0.40, 0.84, 0.84],

    selection_border: [0.26, 0.54, 0.94, 0.54],
    selection_glow: [0.16, 0.44, 0.90],
    selection_grad_mid: [0.84, 0.91, 1.00, 0.42],
    selection_grad_bottom: [0.32, 0.58, 0.96, 0.24],
    selection_bottom_sheen: [0.22, 0.50, 0.94, 0.42],
    soft_selection_shadow: [0.15, 0.40, 0.82],
    document_selection_wash: [0.16, 0.44, 0.90, 0.09],

    divider: [0.42, 0.60, 0.88],
    soft_divider: [0.24, 0.46, 0.80],
    card_border: [0.78, 0.85, 0.93],
    card_soft_bg: [0.912, 0.950, 0.992],
    chip_soft_bg: [0.938, 0.964, 0.994],
    placeholder_fill: [0.85, 0.90, 0.95],
    hairline: [0.74, 0.82, 0.91],

    ink_editor: [0.08, 0.115, 0.165],
    ink_primary: [0.11, 0.16, 0.24],
    ink_row: [0.13, 0.19, 0.28],
    ink_button: [0.14, 0.20, 0.31],
    ink_tab_selected: [0.09, 0.135, 0.205],
    ink_tab_unselected: [0.20, 0.27, 0.38],
    ink_pill: [0.19, 0.28, 0.42],
    ink_secondary: [0.30, 0.40, 0.54],
    ink_muted: [0.35, 0.43, 0.55],
    ink_disabled_send: [0.38, 0.46, 0.58, 0.24],

    chat_user_bubble: [0.64, 0.81, 1.00, 0.48],
    chat_chip_tint: [0.28, 0.44, 0.64],

    editor_code_bg: [0.946, 0.966, 0.988],
    editor_quote_bar: [0.42, 0.51, 0.62],
    table_cell_selected: [0.76, 0.87, 1.00],
    table_cell_header: [0.900, 0.940, 0.988],
    table_cell_body: [0.962, 0.978, 0.994],
    browser_bar_bg: [0.932, 0.956, 0.984],
    browser_hover_bg: [0.81, 0.87, 0.94],
    table_handle_stops: [
        [88. / 255., 152. / 255., 238. / 255.],
        [106. / 255., 164. / 255., 242. / 255.],
        [128. / 255., 178. / 255., 244. / 255.],
    ],

    sidebar_hide_stops: [
        [0.84, 0.92, 1.00, 0.18],
        [0.68, 0.83, 0.98, 0.48],
        [0.50, 0.71, 0.94, 0.72],
    ],
    sidebar_hide_arrow: [0.16, 0.38, 0.68],
    sidebar_reveal_edge: [0.44, 0.64, 0.90],
    sidebar_reveal_ink: [0.15, 0.38, 0.70],

    graph_bg: [0.960, 0.978, 0.994, 1.0],

    css_ink: "#1a2535",
    css_muted: "#4c5f78",
    css_quote_border: "#82afe4",
    css_code_bg: "#eaf1f9",
    css_code_inline_bg: "#e6eef8",
    css_code_lang: "#5c7492",
    css_border: "#ccdaea",
    css_th_bg: "#e9f1fa",
    css_accent: "#1f62c8",
    css_accent_hover: "#144594",
    css_diagram_bg: "#f3f8fd",
    css_copy_ink: "#546b88",
    css_copy_border: "#c7d7e8",
    css_error_bg: "#f4f8fd",
};

pub const ROSE: Palette = Palette {
    window_bg: [0.970, 0.926, 0.940],
    canvas_bg: [0.962, 0.914, 0.930],
    canvas_gradient: [
        [0.958, 0.900, 0.922],
        [0.992, 0.966, 0.975],
        [0.938, 0.878, 0.904],
    ],

    panel_base: [0.92, 0.66, 0.75, 0.06],
    panel_tint: [0.88, 0.58, 0.69, 0.12],
    document_border: [0.88, 0.76, 0.81, 0.62],
    shadow_ink: [0.32, 0.14, 0.21],
    lift_shadow_ink: [0.33, 0.15, 0.22],

    accent: [0.72, 0.22, 0.38],
    accent_deep: [0.56, 0.15, 0.29],
    accent_vivid: [0.78, 0.26, 0.43],
    accent_glow: [0.66, 0.19, 0.35],
    accent_medium: [0.80, 0.42, 0.54],
    accent_muted: [0.62, 0.22, 0.36],

    glass_selected_tint: [0.82, 0.30, 0.46, 0.15],
    glass_primary_tint: [0.72, 0.22, 0.38, 0.84],

    selection_border: [0.84, 0.40, 0.54, 0.52],
    selection_glow: [0.74, 0.26, 0.42],
    selection_grad_mid: [0.98, 0.88, 0.92, 0.42],
    selection_grad_bottom: [0.86, 0.44, 0.58, 0.24],
    selection_bottom_sheen: [0.80, 0.36, 0.50, 0.42],
    soft_selection_shadow: [0.68, 0.24, 0.38],
    document_selection_wash: [0.74, 0.26, 0.42, 0.09],

    divider: [0.82, 0.52, 0.62],
    soft_divider: [0.70, 0.34, 0.46],
    card_border: [0.90, 0.81, 0.85],
    card_soft_bg: [0.984, 0.936, 0.952],
    chip_soft_bg: [0.988, 0.954, 0.966],
    placeholder_fill: [0.93, 0.87, 0.895],
    hairline: [0.88, 0.78, 0.82],

    ink_editor: [0.155, 0.095, 0.118],
    ink_primary: [0.225, 0.125, 0.160],
    ink_row: [0.255, 0.145, 0.185],
    ink_button: [0.28, 0.16, 0.205],
    ink_tab_selected: [0.19, 0.105, 0.135],
    ink_tab_unselected: [0.35, 0.22, 0.27],
    ink_pill: [0.38, 0.22, 0.28],
    ink_secondary: [0.50, 0.34, 0.40],
    ink_muted: [0.52, 0.38, 0.43],
    ink_disabled_send: [0.54, 0.40, 0.45, 0.24],

    chat_user_bubble: [0.96, 0.74, 0.81, 0.48],
    chat_chip_tint: [0.58, 0.34, 0.42],

    editor_code_bg: [0.980, 0.956, 0.964],
    editor_quote_bar: [0.58, 0.45, 0.50],
    table_cell_selected: [0.97, 0.82, 0.87],
    table_cell_header: [0.976, 0.924, 0.942],
    table_cell_body: [0.990, 0.968, 0.976],
    browser_bar_bg: [0.976, 0.946, 0.956],
    browser_hover_bg: [0.92, 0.84, 0.87],
    table_handle_stops: [
        [226. / 255., 126. / 255., 158. / 255.],
        [232. / 255., 144. / 255., 172. / 255.],
        [238. / 255., 162. / 255., 186. / 255.],
    ],

    sidebar_hide_stops: [
        [0.99, 0.88, 0.92, 0.18],
        [0.95, 0.74, 0.82, 0.48],
        [0.88, 0.58, 0.69, 0.72],
    ],
    sidebar_hide_arrow: [0.58, 0.22, 0.34],
    sidebar_reveal_edge: [0.84, 0.54, 0.64],
    sidebar_reveal_ink: [0.60, 0.22, 0.36],

    graph_bg: [0.990, 0.970, 0.977, 1.0],

    css_ink: "#2f1e24",
    css_muted: "#70535d",
    css_quote_border: "#d998ae",
    css_code_bg: "#f7edf1",
    css_code_inline_bg: "#f5e9ee",
    css_code_lang: "#8a6672",
    css_border: "#e8d2da",
    css_th_bg: "#f6ecf0",
    css_accent: "#b5365e",
    css_accent_hover: "#872242",
    css_diagram_bg: "#fcf5f8",
    css_copy_ink: "#7d5c68",
    css_copy_border: "#e4ccd4",
    css_error_bg: "#fcf6f8",
};

pub const AMBER: Palette = Palette {
    window_bg: [0.958, 0.938, 0.900],
    canvas_bg: [0.948, 0.926, 0.886],
    canvas_gradient: [
        [0.940, 0.912, 0.866],
        [0.986, 0.974, 0.948],
        [0.916, 0.884, 0.836],
    ],

    panel_base: [0.86, 0.75, 0.58, 0.075],
    panel_tint: [0.80, 0.68, 0.49, 0.135],
    document_border: [0.85, 0.79, 0.70, 0.64],
    shadow_ink: [0.28, 0.20, 0.11],
    lift_shadow_ink: [0.29, 0.21, 0.12],

    accent: [0.64, 0.38, 0.12],
    accent_deep: [0.49, 0.28, 0.08],
    accent_vivid: [0.70, 0.43, 0.14],
    accent_glow: [0.58, 0.34, 0.10],
    accent_medium: [0.74, 0.52, 0.28],
    accent_muted: [0.56, 0.34, 0.13],

    glass_selected_tint: [0.76, 0.48, 0.18, 0.15],
    glass_primary_tint: [0.64, 0.38, 0.12, 0.85],

    selection_border: [0.78, 0.54, 0.26, 0.54],
    selection_glow: [0.66, 0.40, 0.14],
    selection_grad_mid: [0.97, 0.93, 0.85, 0.44],
    selection_grad_bottom: [0.80, 0.58, 0.30, 0.24],
    selection_bottom_sheen: [0.74, 0.48, 0.20, 0.42],
    soft_selection_shadow: [0.58, 0.36, 0.14],
    document_selection_wash: [0.66, 0.40, 0.14, 0.095],

    divider: [0.76, 0.62, 0.44],
    soft_divider: [0.62, 0.44, 0.24],
    card_border: [0.88, 0.83, 0.75],
    card_soft_bg: [0.974, 0.952, 0.916],
    chip_soft_bg: [0.982, 0.966, 0.938],
    placeholder_fill: [0.92, 0.885, 0.835],
    hairline: [0.85, 0.80, 0.72],

    ink_editor: [0.145, 0.115, 0.082],
    ink_primary: [0.210, 0.160, 0.110],
    ink_row: [0.240, 0.185, 0.125],
    ink_button: [0.265, 0.205, 0.140],
    ink_tab_selected: [0.180, 0.135, 0.090],
    ink_tab_unselected: [0.34, 0.27, 0.19],
    ink_pill: [0.36, 0.27, 0.17],
    ink_secondary: [0.47, 0.39, 0.29],
    ink_muted: [0.50, 0.42, 0.33],
    ink_disabled_send: [0.52, 0.44, 0.35, 0.25],

    chat_user_bubble: [0.93, 0.83, 0.68, 0.50],
    chat_chip_tint: [0.54, 0.42, 0.28],

    editor_code_bg: [0.972, 0.960, 0.940],
    editor_quote_bar: [0.56, 0.48, 0.38],
    table_cell_selected: [0.94, 0.86, 0.74],
    table_cell_header: [0.964, 0.938, 0.896],
    table_cell_body: [0.986, 0.976, 0.958],
    browser_bar_bg: [0.968, 0.952, 0.926],
    browser_hover_bg: [0.90, 0.85, 0.78],
    table_handle_stops: [
        [208. / 255., 158. / 255., 96. / 255.],
        [216. / 255., 172. / 255., 114. / 255.],
        [224. / 255., 186. / 255., 134. / 255.],
    ],

    sidebar_hide_stops: [
        [0.97, 0.92, 0.84, 0.18],
        [0.91, 0.82, 0.68, 0.48],
        [0.82, 0.69, 0.51, 0.72],
    ],
    sidebar_hide_arrow: [0.52, 0.32, 0.12],
    sidebar_reveal_edge: [0.78, 0.62, 0.42],
    sidebar_reveal_ink: [0.54, 0.33, 0.12],

    graph_bg: [0.986, 0.978, 0.962, 1.0],

    css_ink: "#2b2218",
    css_muted: "#6b5a46",
    css_quote_border: "#cca678",
    css_code_bg: "#f5efe6",
    css_code_inline_bg: "#f2ebe0",
    css_code_lang: "#847059",
    css_border: "#e4d8c8",
    css_th_bg: "#f4ede3",
    css_accent: "#9e5e1d",
    css_accent_hover: "#734210",
    css_diagram_bg: "#faf6f0",
    css_copy_ink: "#786550",
    css_copy_border: "#dfd2c1",
    css_error_bg: "#faf7f2",
};

thread_local! {
    static CURRENT: Cell<ThemeId> = const { Cell::new(ThemeId::Lavender) };
}

pub fn current() -> ThemeId {
    CURRENT.with(Cell::get)
}

pub fn palette() -> &'static Palette {
    current().palette()
}

pub fn set_current(id: ThemeId) {
    CURRENT.with(|c| c.set(id));
}

pub unsafe fn load_saved() -> ThemeId {
    let defaults: Retained<AnyObject> = msg_send![class!(NSUserDefaults), standardUserDefaults];
    let saved: Option<Retained<NSString>> =
        msg_send![&defaults, stringForKey: &*NSString::from_str(DEFAULTS_KEY)];
    let id = saved
        .as_deref()
        .and_then(|s| ThemeId::from_key(&s.to_string()))
        .unwrap_or(ThemeId::Lavender);
    set_current(id);
    id
}

pub unsafe fn save_current(id: ThemeId) {
    set_current(id);
    let defaults: Retained<AnyObject> = msg_send![class!(NSUserDefaults), standardUserDefaults];
    let _: () = msg_send![
        &defaults,
        setObject: &*NSString::from_str(id.key()),
        forKey: &*NSString::from_str(DEFAULTS_KEY)
    ];
}

pub fn rgb(c: Rgb) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c[0], c[1], c[2], 1.0)
}

pub fn rgb_alpha(c: Rgb, a: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c[0], c[1], c[2], a)
}

pub fn rgba(c: Rgba) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c[0], c[1], c[2], c[3])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_keys_round_trip() {
        for id in ThemeId::ALL {
            assert_eq!(ThemeId::from_key(id.key()), Some(id));
            assert!(!id.title().is_empty());
            assert!(!id.subtitle().is_empty());
        }
        assert_eq!(ThemeId::from_key("grey"), Some(ThemeId::Gray));
        assert_eq!(ThemeId::from_key("unknown"), None);
    }

    #[test]
    fn current_theme_switches_active_palette() {
        let before = current();
        set_current(ThemeId::Gray);
        assert_eq!(current(), ThemeId::Gray);
        assert_eq!(palette().accent, GRAY.accent);
        set_current(ThemeId::Green);
        assert_eq!(current(), ThemeId::Green);
        assert_eq!(palette().accent, GREEN.accent);
        set_current(before);
    }

    #[test]
    fn palettes_keep_valid_srgb_channels() {
        for id in ThemeId::ALL {
            let p = id.palette();
            for c in [
                p.window_bg,
                p.canvas_bg,
                p.canvas_gradient[0],
                p.canvas_gradient[1],
                p.canvas_gradient[2],
                p.accent,
                p.accent_deep,
                p.accent_vivid,
                p.accent_glow,
                p.accent_medium,
                p.ink_primary,
                p.ink_editor,
            ] {
                for ch in c {
                    assert!((0.0..=1.0).contains(&ch), "out of range channel in {id:?}");
                }
            }
            for ch in p.graph_bg {
                assert!((0.0..=1.0).contains(&ch));
            }
        }
    }
}

//! The databases' logos, to tell them apart at a glance. See
//! `assets/logos/LICENSE.txt`.

use crate::core::model::driver::Driver;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::{Arc, LazyLock};

/// In the order of [`index`].
static LOGOS: LazyLock<[Arc<Image>; 7]> = LazyLock::new(|| {
    [
        include_bytes!("../../assets/logos/postgresql.svg").as_slice(),
        include_bytes!("../../assets/logos/mysql.svg").as_slice(),
        include_bytes!("../../assets/logos/duckdb.svg").as_slice(),
        include_bytes!("../../assets/logos/mongodb.svg").as_slice(),
        include_bytes!("../../assets/logos/redis.svg").as_slice(),
        include_bytes!("../../assets/logos/sqlite.svg").as_slice(),
        include_bytes!("../../assets/logos/clickhouse.svg").as_slice(),
    ]
    .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec())))
});

fn index(driver: Driver) -> usize {
    match driver {
        Driver::Postgres => 0,
        Driver::MySql => 1,
        Driver::DuckDb => 2,
        Driver::MongoDb => 3,
        Driver::Redis => 4,
        Driver::Sqlite => 5,
        Driver::ClickHouse => 6,
    }
}

pub fn driver_logo(driver: Driver, size: Pixels, cx: &App) -> Div {
    div()
        .flex_none()
        .p(px(1.))
        .rounded_md()
        // Dark ink, which a dark background would swallow.
        .when(cx.theme().is_dark(), |chip| chip.bg(rgb(0xf4f4f5)))
        .child(img(LOGOS[index(driver)].clone()).size(size))
}

/// A tile to choose a kind of database by: its logo over its name.
pub fn driver_card(
    id: impl Into<ElementId>,
    driver: Driver,
    label: String,
    selected: bool,
    cx: &App,
) -> Button {
    let theme = cx.theme();
    let (primary, secondary) = (theme.primary, theme.secondary);
    Button::new(id)
        .outline()
        .flex_1()
        .min_w_0()
        .h(px(78.))
        .when(selected, |card| card.border_color(primary).bg(secondary))
        .child(
            v_flex()
                .items_center()
                .gap_1()
                .child(driver_logo(driver, px(32.), cx))
                .child(div().text_xs().child(label)),
        )
}

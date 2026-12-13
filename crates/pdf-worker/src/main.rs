//! PDF の描画 Worker（trunk の data-type="worker" でビルドし、画面の pdf_app.rs が PDF を開くときに起動する）。
//! 画面とのやりとりは paper_reader_shared::pdf_render の型（JSON）と ArrayBuffer。

#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
mod engine;
#[cfg(target_arch = "wasm32")]
mod worker;

#[cfg(target_arch = "wasm32")]
fn main() {
    worker::start();
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {}

#[path = "../windows-product.rs"]
mod product;

fn main() {
    product::configure(
        "NothingVpn.Desktop.Wpf.exe",
        "nothing",
        "nothing-vpn-preview",
    );
}

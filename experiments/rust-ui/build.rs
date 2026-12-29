#[path = "../windows-product.rs"]
mod product;

fn main() {
    product::configure(
        "NothingVpn.Desktop.Wpf.exe",
        "Connecting Bridge",
        "nothing-vpn-preview",
    );
}

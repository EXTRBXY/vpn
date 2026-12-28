#[path = "../windows-product.rs"]
mod product;

fn main() {
    product::configure(
        "NothingVpn.Desktop.Wpf.exe",
        "Nothing VPN Desktop",
        "nothing-vpn-preview",
    );
}

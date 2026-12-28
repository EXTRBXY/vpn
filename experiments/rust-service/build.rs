#[path = "../windows-product.rs"]
mod product;

fn main() {
    product::configure(
        "NothingVpn.Service.exe",
        "Nothing VPN Service",
        "nothing-vpn-service",
    );
}

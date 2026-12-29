#[path = "../windows-product.rs"]
mod product;

fn main() {
    product::configure(
        "NothingVpn.Service.exe",
        "Connecting Bridge Service",
        "nothing-vpn-service",
    );
}

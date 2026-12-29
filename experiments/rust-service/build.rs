#[path = "../windows-product.rs"]
mod product;

fn main() {
    product::configure(
        "NothingVpn.Service.exe",
        "nothing Service",
        "nothing-vpn-service",
    );
}

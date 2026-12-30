// Own
//! Seeing a screen from another place, with the protocol of VNC. A [`session::Session`] is what is spoken with one client: it takes bytes and gives bytes, and knows nothing of where they come from, so that all of it is
//! tried without a network.
pub mod encode;
pub mod pixels;
pub mod server;
pub mod session;
pub mod websocket;

/// The head of a rectangle: where it is, its size, and how it is sent.
fn head(out: &mut Vec<u8>, at: [u16; 4], encoding: i32) {
    at.iter().for_each(|n| out.extend(n.to_be_bytes()));
    out.extend(encoding.to_be_bytes());
}

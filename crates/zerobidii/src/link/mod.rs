//! 0BIDII Link: the everyday-driver side of 0BIDII.
//!
//! Brings back what HondaLink's free "Link" tier used to show (fuel, range, mileage,
//! oil life, warning lights, battery), read from the car instead of Honda's servers,
//! and serves it to a phone.
//!
//! - `reader`    the small read-only interface the Link features need from the adapter
//! - `status`    fuel level, range, odometer, check-engine light, 12 V battery
//! - `oil_life`  an oil-life estimate you calibrate against the dash
//! - `did_hunt`  a read-only scanner that hunts for Honda's own oil-life value
//! - `store`     what Link remembers between runs (~/0BIDII/link/state.json)
//! - `monitor`   keeps the status fresh while 0BIDII is connected
//! - `server`    the phone app: on your Wi-Fi, as a headless car box, or as a relay
//!
//! Nothing in here can write to the car. Every request goes through `Elm327::query()`,
//! 0BIDII's read-only choke point; the Link server has no route into `service`.

pub mod did_hunt;
pub mod monitor;
pub mod oil_life;
pub mod reader;
pub mod server;
pub mod status;
pub mod store;

//! Esqueleto da controladora (a implementação substitui este arquivo).

use super::Reply;
use crate::Ctx;
use std::rc::Rc;

pub fn wire(_ctx: &Rc<Ctx>) {}

#[allow(dead_code)]
pub fn on_enter(_ctx: &Ctx) {}

pub fn on_reply(_ctx: &Ctx, _action: &str, _result: Reply) {}

pub fn on_connected(_ctx: &Ctx) {}

pub fn on_event(_ctx: &Ctx, _ev: &kai_protocol::EventEnvelope) {}

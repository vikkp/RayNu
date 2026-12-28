//! Controller-portable disk seam for ADR-028 P3-A.
//!
//! Pillar: [Z] [D]
//! Proven Core: **outside** (ADR-002).
//!
//! `DiskExtent` sits over `disk_store` flags. Templates and snapshots are
//! read-only. Wave 12 `B15` / `B16` attach here later. This file does not
//! implement clone or snapshot. The PERC backend posts through the 32-slot
//! MFI pool and stays portable across H730P / H740P / H750.

use crate::mgmt::disk_store::{DISK_FLAG_SNAPSHOT, DISK_FLAG_TEMPLATE};
use crate::mgmt::megaraid::{
    perc_async_finish_and_release, perc_async_poll, perc_async_ready, perc_async_submit_read,
    perc_async_submit_write, PercPoll, PercSubmitErr, PercToken,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskExtent {
    pub spare_off: u64,
    pub disk_bytes: u64,
    pub flags: u32,
}

impl DiskExtent {
    pub fn allows_write(&self) -> bool {
        self.flags & (DISK_FLAG_TEMPLATE | DISK_FLAG_SNAPSHOT) == 0
    }

    pub fn validate_range(&self, off: u64, len: usize) -> bool {
        if len == 0 {
            return false;
        }
        off.checked_add(len as u64)
            .is_some_and(|end| end <= self.disk_bytes)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockToken {
    pub perc: PercToken,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockPoll {
    Pending,
    Done { ok: bool },
    TimedOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockErr {
    Full,
    BadRange,
    ReadOnly,
    NotReady,
    Io,
}

pub trait BlockBackend {
    fn submit_read(
        &mut self,
        extent: DiskExtent,
        off: u64,
        len: usize,
    ) -> Result<BlockToken, BlockErr>;
    fn submit_write(
        &mut self,
        extent: DiskExtent,
        off: u64,
        data: &[u8],
    ) -> Result<BlockToken, BlockErr>;
    fn poll(&mut self, token: BlockToken) -> BlockPoll;
    fn finish_and_release(&mut self, token: BlockToken, dst: Option<&mut [u8]>) -> bool;
    fn flush_sync(&mut self) -> bool;
}

/// PERC H740P Mini backend over the 32-slot MFI pool.
pub struct PercBlockBackend;

impl PercBlockBackend {
    pub const fn new() -> Self {
        Self
    }

    pub fn finish_with<F: FnOnce(&[u8]) -> bool>(&mut self, token: BlockToken, f: F) -> bool {
        crate::mgmt::megaraid::perc_async_finish_with(token.perc, f)
    }

    pub fn submit_write_with<F: FnOnce(&mut [u8]) -> bool>(
        &mut self,
        extent: DiskExtent,
        off: u64,
        len: usize,
        fill: F,
    ) -> Result<BlockToken, BlockErr> {
        if !extent.allows_write() {
            return Err(BlockErr::ReadOnly);
        }
        if !extent.validate_range(off, len) {
            return Err(BlockErr::BadRange);
        }
        if !perc_async_ready() {
            return Err(BlockErr::NotReady);
        }
        map_submit(crate::mgmt::megaraid::perc_async_submit_write_with(
            extent.spare_off,
            extent.disk_bytes,
            off,
            len,
            fill,
        ))
    }
}

impl BlockBackend for PercBlockBackend {
    fn submit_read(
        &mut self,
        extent: DiskExtent,
        off: u64,
        len: usize,
    ) -> Result<BlockToken, BlockErr> {
        if !extent.validate_range(off, len) {
            return Err(BlockErr::BadRange);
        }
        if !perc_async_ready() {
            return Err(BlockErr::NotReady);
        }
        map_submit(perc_async_submit_read(
            extent.spare_off,
            extent.disk_bytes,
            off,
            len,
        ))
    }

    fn submit_write(
        &mut self,
        extent: DiskExtent,
        off: u64,
        data: &[u8],
    ) -> Result<BlockToken, BlockErr> {
        if !extent.allows_write() {
            return Err(BlockErr::ReadOnly);
        }
        if !extent.validate_range(off, data.len()) {
            return Err(BlockErr::BadRange);
        }
        if !perc_async_ready() {
            return Err(BlockErr::NotReady);
        }
        map_submit(perc_async_submit_write(
            extent.spare_off,
            extent.disk_bytes,
            off,
            data,
        ))
    }

    fn poll(&mut self, token: BlockToken) -> BlockPoll {
        match perc_async_poll(token.perc) {
            PercPoll::Pending => BlockPoll::Pending,
            PercPoll::Done { ok } => BlockPoll::Done { ok },
            PercPoll::TimedOut => BlockPoll::TimedOut,
        }
    }

    fn finish_and_release(&mut self, token: BlockToken, dst: Option<&mut [u8]>) -> bool {
        perc_async_finish_and_release(token.perc, dst)
    }

    fn flush_sync(&mut self) -> bool {
        crate::mgmt::megaraid::perc_image_flush()
    }
}

fn map_submit(r: Result<PercToken, PercSubmitErr>) -> Result<BlockToken, BlockErr> {
    match r {
        Ok(perc) => Ok(BlockToken { perc }),
        Err(PercSubmitErr::Full) => Err(BlockErr::Full),
        Err(PercSubmitErr::BadRange) => Err(BlockErr::BadRange),
        Err(PercSubmitErr::NotReady) => Err(BlockErr::NotReady),
        Err(PercSubmitErr::Io) => Err(BlockErr::Io),
    }
}

#[cfg(test)]
#[path = "block_backend_test.rs"]
mod block_backend_test;

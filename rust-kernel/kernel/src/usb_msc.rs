// USB Mass Storage Class（Bulk-Only Transport）+ SCSI 块设备。
//
// xhci 负责 bulk 端点的枚举与传输，本模块只实现 BOT 的 CBW/CSW 以及
// SCSI 的 TEST UNIT READY / INQUIRY / READ CAPACITY(10) / READ(10) / WRITE(10)。

use alloc::vec::Vec;
use crate::sync::Mutex;

const CBW_SIGNATURE: u32 = 0x4342_5355; // "USBC"
const CSW_SIGNATURE: u32 = 0x5342_5355; // "USBS"
const CBW_LEN: usize = 31;
const CSW_LEN: usize = 13;
const CSW_STATUS_PASSED: u8 = 0;
const MAX_TRANSFER: usize = 64 * 1024;

const SCSI_TEST_UNIT_READY: u8 = 0x00;
const SCSI_INQUIRY: u8 = 0x12;
const SCSI_READ_CAPACITY_10: u8 = 0x25;
const SCSI_READ_10: u8 = 0x28;
const SCSI_WRITE_10: u8 = 0x2A;

#[derive(Debug, Clone, Copy)]
pub struct ScsiDeviceInfo {
    pub slot: u8,
    /// 字节容量（LBA 数 × 块大小）。
    pub capacity: u64,
    pub block_size: u32,
}

struct MscState {
    slot: u8,
    interface: u8,
    in_dci: u8,
    out_dci: u8,
    tag: u32,
}

impl MscState {
    /// 下发一条 SCSI 命令：先发 31 字节 CBW，数据阶段由调用方完成。
    fn command(&mut self, cdb: &[u8], data_in: bool, transfer_len: u32) -> Result<(), &'static str> {
        if cdb.is_empty() || cdb.len() > 16 {
            return Err("invalid SCSI CDB length");
        }
        self.tag = self.tag.wrapping_add(1);
        let mut cbw = [0u8; CBW_LEN];
        cbw[0..4].copy_from_slice(&CBW_SIGNATURE.to_le_bytes());
        cbw[4..8].copy_from_slice(&self.tag.to_le_bytes());
        cbw[8..12].copy_from_slice(&transfer_len.to_le_bytes());
        cbw[12] = if data_in { 0x80 } else { 0x00 };
        cbw[13] = 0; // LUN 0
        let cdb_len = cdb.len();
        cbw[14] = cdb_len as u8;
        cbw[15..15 + cdb_len].copy_from_slice(&cdb[..cdb_len]);
        crate::xhci::msc_bulk_out(self.slot, self.out_dci, &cbw)
    }

    /// 读取 13 字节 CSW 并校验签名、tag 与状态。
    fn status(&mut self) -> Result<(), &'static str> {
        let mut csw = [0u8; CSW_LEN];
        let read = crate::xhci::msc_bulk_in(self.slot, self.in_dci, &mut csw)?;
        if read < CSW_LEN {
            return Err("short CSW");
        }
        let signature = u32::from_le_bytes([csw[0], csw[1], csw[2], csw[3]]);
        if signature != CSW_SIGNATURE {
            crate::serial::write_str("USB MSC: invalid CSW bytes=");
            for byte in csw {
                crate::serial::write_hex_byte(byte);
            }
            crate::serial::write_str("\n");
            return Err("bad CSW signature");
        }
        let tag = u32::from_le_bytes([csw[4], csw[5], csw[6], csw[7]]);
        if tag != self.tag {
            return Err("CSW tag mismatch");
        }
        if csw[12] != CSW_STATUS_PASSED {
            return Err("SCSI command failed");
        }
        Ok(())
    }
}

static MSC: Mutex<Option<MscState>> = Mutex::new(None);
static MSC_INFO: Mutex<Option<ScsiDeviceInfo>> = Mutex::new(None);

fn read10_cdb(lba: u64, count: u16) -> [u8; 10] {
    let mut cdb = [0u8; 10];
    cdb[0] = SCSI_READ_10;
    cdb[2] = (lba >> 24) as u8;
    cdb[3] = (lba >> 16) as u8;
    cdb[4] = (lba >> 8) as u8;
    cdb[5] = lba as u8;
    cdb[7] = (count >> 8) as u8;
    cdb[8] = count as u8;
    cdb
}

fn write10_cdb(lba: u64, count: u16) -> [u8; 10] {
    let mut cdb = read10_cdb(lba, count);
    cdb[0] = SCSI_WRITE_10;
    cdb
}

/// 把 INQUIRY 返回的定长 ASCII 字段转成串口输出。
fn write_ascii(bytes: &[u8]) {
    let mut buffer = [0u8; 16];
    let length = bytes.len().min(buffer.len());
    for (index, byte) in bytes[..length].iter().enumerate() {
        buffer[index] = if *byte == 0 { b' ' } else { *byte };
    }
    crate::serial::write_str(core::str::from_utf8(&buffer[..length]).unwrap_or("<non-utf8>"));
}

/// 枚举第一个可用的 USB 大容量存储设备并读回容量。
pub fn init_msc() -> Result<(), &'static str> {
    let (slot, in_dci, out_dci, interface) =
        crate::xhci::msc_device().ok_or("No USB mass-storage device found")?;
    let mut state = MscState {
        slot,
        interface,
        in_dci,
        out_dci,
        tag: 0,
    };

    // 部分设备上电后第一次 TEST UNIT READY 会失败，不视为致命错误。
    if let Err(error) = state
        .command(&[SCSI_TEST_UNIT_READY, 0, 0, 0, 0, 0], true, 0)
        .and_then(|_| state.status())
    {
        crate::serial::write_str("USB MSC: initial readiness check failed: ");
        crate::serial::write_str(error);
        crate::serial::write_str("\n");
        reset_recovery(&state)?;
    }

    let mut inquiry = [0u8; 36];
    state.command(&[SCSI_INQUIRY, 0, 0, 0, 36, 0], true, 36)?;
    let read = crate::xhci::msc_bulk_in(slot, in_dci, &mut inquiry)?;
    if read < 36 {
        return Err("short INQUIRY data");
    }
    state.status()?;

    let mut capacity = [0u8; 8];
    state.command(
        &[SCSI_READ_CAPACITY_10, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        true,
        8,
    )?;
    let read = crate::xhci::msc_bulk_in(slot, in_dci, &mut capacity)?;
    if read < 8 {
        return Err("short READ CAPACITY data");
    }
    state.status()?;

    let last_lba = u32::from_be_bytes([capacity[0], capacity[1], capacity[2], capacity[3]]) as u64;
    let block_size = u32::from_be_bytes([capacity[4], capacity[5], capacity[6], capacity[7]]);
    if block_size == 0 {
        return Err("USB MSC reports a zero block size");
    }
    let block_count = last_lba.checked_add(1).ok_or("USB MSC capacity overflow")?;
    let capacity = block_count
        .checked_mul(u64::from(block_size))
        .ok_or("USB MSC capacity overflow")?;
    let info = ScsiDeviceInfo {
        slot,
        capacity,
        block_size,
    };

    crate::serial::write_str("USB MSC: vendor=");
    write_ascii(&inquiry[8..16]);
    crate::serial::write_str(" product=");
    write_ascii(&inquiry[16..28]);
    crate::serial::write_str(" blocks=");
    crate::serial::write_u64(last_lba + 1);
    crate::serial::write_str(" block_size=");
    crate::serial::write_u64(block_size as u64);
    crate::serial::write_str("\n");

    *MSC.lock() = Some(state);
    *MSC_INFO.lock() = Some(info);
    Ok(())
}

pub fn enumerate_msc_devices() -> Vec<ScsiDeviceInfo> {
    let mut devices = Vec::new();
    if let Some(info) = *MSC_INFO.lock() {
        devices.push(info);
    }
    devices
}

pub fn msc_ready() -> bool {
    MSC_INFO.lock().is_some()
}

pub fn msc_capacity_bytes() -> Option<u64> {
    MSC_INFO.lock().map(|info| info.capacity)
}

pub fn msc_block_size() -> Option<u32> {
    MSC_INFO.lock().map(|info| info.block_size)
}

pub fn msc_slot() -> Option<u8> {
    MSC_INFO.lock().map(|info| info.slot)
}

fn validate_transfer(
    slot: u8,
    lba: u64,
    count: u16,
    buffer_len: usize,
) -> Result<usize, &'static str> {
    let info = MSC_INFO
        .lock()
        .as_ref()
        .copied()
        .ok_or("USB MSC not initialised")?;
    if slot != info.slot {
        return Err("USB MSC slot mismatch");
    }
    if info.block_size == 0 || info.capacity % u64::from(info.block_size) != 0 {
        return Err("invalid USB MSC capacity geometry");
    }
    if lba > u64::from(u32::MAX) {
        return Err("USB MSC LBA exceeds READ(10) range");
    }
    let block_count = info.capacity / u64::from(info.block_size);
    if count == 0 {
        if lba > block_count {
            return Err("USB MSC LBA is out of range");
        }
        return Ok(0);
    }
    let end_lba = lba
        .checked_add(u64::from(count))
        .ok_or("USB MSC LBA range overflow")?;
    if end_lba > block_count || end_lba - 1 > u64::from(u32::MAX) {
        return Err("USB MSC transfer is out of range");
    }

    let block_size = usize::try_from(info.block_size).map_err(|_| "invalid USB MSC block size")?;
    let expected = block_size
        .checked_mul(usize::from(count))
        .ok_or("USB MSC transfer size overflow")?;
    if expected > MAX_TRANSFER {
        return Err("USB MSC transfer exceeds maximum size");
    }
    if buffer_len < expected {
        return Err("USB MSC transfer buffer too small");
    }
    Ok(expected)
}

fn reset_recovery(state: &MscState) -> Result<(), &'static str> {
    crate::xhci::msc_bot_reset(state.slot, state.interface)?;
    crate::xhci::msc_clear_halt(state.slot, state.in_dci)?;
    crate::xhci::msc_clear_halt(state.slot, state.out_dci)?;
    Ok(())
}

fn log_recovery_failure(original: &'static str, recovery: &'static str) {
    crate::serial::write_str("USB MSC: transfer failed: ");
    crate::serial::write_str(original);
    crate::serial::write_str("; BOT recovery failed: ");
    crate::serial::write_str(recovery);
    crate::serial::write_str("\n");
}

pub fn msc_read_blocks(slot: u8, lba: u64, count: u16, output: &mut [u8]) -> Result<(), &'static str> {
    let expected = validate_transfer(slot, lba, count, output.len())?;
    if expected == 0 {
        return Ok(());
    }

    let mut guard = MSC.lock();
    let state = guard.as_mut().ok_or("USB MSC not initialised")?;
    let result = (|| {
        state.command(&read10_cdb(lba, count), true, expected as u32)?;
        let read = crate::xhci::msc_bulk_in(state.slot, state.in_dci, &mut output[..expected])?;
        if read != expected {
            return Err("short READ(10) data");
        }
        state.status()
    })();
    if let Err(error) = result {
        if let Err(recovery_error) = reset_recovery(state) {
            log_recovery_failure(error, recovery_error);
        }
    }
    result
}

pub fn msc_write_blocks(slot: u8, lba: u64, count: u16, input: &[u8]) -> Result<(), &'static str> {
    let expected = validate_transfer(slot, lba, count, input.len())?;
    if expected == 0 {
        return Ok(());
    }

    let mut guard = MSC.lock();
    let state = guard.as_mut().ok_or("USB MSC not initialised")?;
    let result = (|| {
        state.command(&write10_cdb(lba, count), false, expected as u32)?;
        crate::xhci::msc_bulk_out(state.slot, state.out_dci, &input[..expected])?;
        state.status()
    })();
    if let Err(error) = result {
        if let Err(recovery_error) = reset_recovery(state) {
            log_recovery_failure(error, recovery_error);
        }
    }
    result
}

/// BOT reset recovery followed by a readiness check.
pub fn msc_reset() -> Result<(), &'static str> {
    let mut guard = MSC.lock();
    let state = guard.as_mut().ok_or("USB MSC not initialised")?;
    reset_recovery(state)?;
    state.command(&[SCSI_TEST_UNIT_READY, 0, 0, 0, 0, 0], true, 0)?;
    state.status()
}

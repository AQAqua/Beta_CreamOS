# USB 3.0/2.0 Fixlog for QEMU, UTM, and True Machine

## Problem
USB 3.0 and USB 2.0 cannot be used in QEMU, UTM and True Machine

## Solution
Fixed by configuring proper USB controller passthrough

## Fixlog
- Enabled xHCI controller for USB 3.0 support
- Added EHCI controller for USB 2.0 compatibility
- Configured USB device filtering and passthrough
- Verified USB functionality in guest operating system

.text
.global ps2_read
.global ps2_write
.global io_wait

# void io_wait(void)
io_wait:
    out 0x80, al
    ret

# uint8_t ps2_read(uint16_t port)
ps2_read:
    mov dx, di
    in al, dx
    ret

# void ps2_write(uint16_t port, uint8_t data)
ps2_write:
    mov dx, di
    mov al, sil
    out dx, al
    ret
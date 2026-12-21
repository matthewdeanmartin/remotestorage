"""Print the board's serial log without resetting it (make monitor PORT=COMn).

DTR/RTS stay low, so opening the port never reboots the board. Ctrl+C
stops. An optional second argument stops after that many seconds.
`--reset` (last argument) deliberately restarts the board once the port is
open, to capture a complete boot log.
"""
import sys
import time

import serial


def main():
    args = [a for a in sys.argv[1:] if a != "--reset"]
    reset = "--reset" in sys.argv
    if not args:
        sys.exit("Usage: python scripts/monitor.py COMn [seconds] [--reset]")
    limit = float(args[1]) if len(args) > 1 else None
    port = serial.Serial()
    port.port = args[0]
    port.baudrate = 115200
    port.timeout = 0.2
    port.dtr = False
    port.rts = False
    port.open()
    if reset:
        # The hard reset esptool uses on USB-Serial/JTAG: pulse EN via RTS.
        port.rts = True
        time.sleep(0.1)
        port.rts = False
    started = time.monotonic()
    try:
        while limit is None or time.monotonic() - started < limit:
            data = port.read(4096)
            if data:
                sys.stdout.write(data.decode("utf-8", errors="replace"))
                sys.stdout.flush()
    except KeyboardInterrupt:
        pass
    finally:
        port.close()


if __name__ == "__main__":
    main()

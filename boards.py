"""The physical board(s) this app runs on, for miniframework's boardsafe.
Replacing a board is a deliberate edit to `mac`.
"""
from pathlib import Path

from boardsafe.boards import Board

ROOT = Path(__file__).resolve().parent

BOARDS = {
    's3': Board(
        id='s3', name='ESP32-S3 N16R8 DevKitC-1 (remotestorage)', app='remotestorage', chip='esp32s3',
        target='xtensa-esp32s3-espidf', flash_size='16MB', bootloader_offset=0x0,
        hostname='remotestorage.local', mac='a4:cb:8f:d3:60:38', target_dir='C:/tmp/rs-s3',
        binary='remotestorage-esp32', partitions='partitions.csv',
        after='watchdog_reset',
        web_dir='.embuild/web', root=ROOT, cert='remotestorage', ca='certs/household-ca.crt'),
}

"""Build local country tables from sapics/ip-location-db server-country CSV releases."""
from ipaddress import ip_address
from pathlib import Path
import sys
assets = Path(__file__).resolve().parents[1] / "assets"
index = {row.split('|')[0]: i for i, row in enumerate((assets / 'places.txt').read_text(encoding='utf8').splitlines())}
assert len(index)<255
for version, width, file in [(4, 4, sys.argv[1]), (6, 8, sys.argv[2])]:
    # Keep only whole /64s for IPv6. Ignore more specific locations.
    block = 1 << (0 if version == 4 else 64)
    end = 0
    prev = 255
    data = bytearray()
    def add(start, code):
        global prev
        if code != prev:
            data.extend(start.to_bytes(width,'big'))
            data.append(code)
            prev=code
    for row in Path(file).read_text().splitlines():
        first,last,country = row.split(',')
        a=(int(ip_address(first))+block-1)//block
        b=(int(ip_address(last))+1)//block
        if a>=b:
            continue
        assert a>=end
        if a>end:
            add(end,255)
        add(a,index.get(country,255))
        end=b
    if end < (1<<(width*8)):
        add(end,255)
    (assets/f'ip{version}.bin').write_bytes(data)
    print(version,len(data)//(width+1),len(data))

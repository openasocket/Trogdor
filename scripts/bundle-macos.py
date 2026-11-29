#!/usr/bin/env python3
"""Package one desktop executable. --render makes an accessory app for invisible capture tests."""
import argparse, pathlib, plistlib, shutil, struct
p=argparse.ArgumentParser();p.add_argument('--binary',type=pathlib.Path,required=True);p.add_argument('--output',type=pathlib.Path,required=True);p.add_argument('--render',action='store_true');a=p.parse_args()
root=pathlib.Path(__file__).resolve().parent.parent
contents=a.output/'Contents';(contents/'MacOS').mkdir(parents=True,exist_ok=True);(contents/'Resources').mkdir(exist_ok=True)
shutil.copy2(a.binary,contents/'MacOS/trogdor-desktop')
icon=(root/'assets/brand/options/02-burninator-ink/icon-1024.png').read_bytes()
chunk=b'ic10'+struct.pack('>I',len(icon)+8)+icon
(contents/'Resources/Trogdor.icns').write_bytes(b'icns'+struct.pack('>I',len(chunk)+8)+chunk)
info={'CFBundleIdentifier':'dev.trogdor.render' if a.render else 'dev.trogdor.desktop','CFBundleName':'Trogdor Render' if a.render else 'Trogdor','CFBundleDisplayName':'Trogdor','CFBundleExecutable':'trogdor-desktop','CFBundleIconFile':'Trogdor.icns','CFBundlePackageType':'APPL','CFBundleShortVersionString':'0.1.0','CFBundleVersion':'1','NSHighResolutionCapable':True,'LSUIElement':a.render}
(contents/'Info.plist').write_bytes(plistlib.dumps(info));print(a.output.resolve())

# kept.py <profile>: the marker is still there and every device is still off
import json,os,sqlite3,sys
c=sqlite3.connect(os.path.join(sys.argv[1],'videorc.sqlite3')); g=lambda k:(c.execute('select value_json from app_settings where key=?',(k,)).fetchone() or [None])[0]
v=json.loads(g('ui:videorc.captureConfig')); v=json.loads(v) if isinstance(v,str) else v
s=v.get('sources',{}); bad=[k for k in('cameraOff','captureOff','microphoneOff') if s.get(k) is not True]
ok=g('ui:w42.proofMarker')=='"kept"' and not bad
print('marker',g('ui:w42.proofMarker'),'devices not off:',bad or 'none'); sys.exit(0 if ok else 1)

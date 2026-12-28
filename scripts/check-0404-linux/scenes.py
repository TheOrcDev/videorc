# scenes.py put|show <profile>: writes the old Horizon library while the app is closed; shows the library and needs the three scenes
import json,os,sqlite3,sys,datetime
c=sqlite3.connect(os.path.join(sys.argv[2],'videorc.sqlite3')); k='videorc.scenes.v2'
if sys.argv[1]=='put':
    v=json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)),'old-horizon.json'),encoding='utf-8'))['put'][k]
    c.execute('INSERT OR REPLACE INTO app_settings VALUES (?,?,?)',('ui:'+k,json.dumps(v),datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ'))); c.commit(); print('old Horizon library written'); sys.exit(0)
v=json.loads(c.execute('select value_json from app_settings where key=?',('ui:'+k,)).fetchone()[0]); v=json.loads(v) if isinstance(v,str) else v
n={s['name']:((s.get('background') or {}).get('live') or {}) for s in v['scenes']}; print('library:',json.dumps(n)); sys.exit(0 if {'Old Silver Line','Old Orbit','Old Coal Edge'}<=set(n) else 1)

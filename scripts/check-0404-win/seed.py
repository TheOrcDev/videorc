# seed.py <profile> <new version>: every device off, no ids, no scenes, onboarding done
import json,os,sqlite3,sys,datetime
p,v=sys.argv[1],sys.argv[2]; os.makedirs(p,exist_ok=True)
cap=json.dumps(json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)),'seed-capture.json'),encoding='utf-8')))
now=datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')
c=sqlite3.connect(os.path.join(p,'videorc.sqlite3'))
c.execute('CREATE TABLE IF NOT EXISTS app_settings (key TEXT PRIMARY KEY, value_json TEXT NOT NULL, updated_at TEXT NOT NULL)')
for k,x in {'ui:videorc.onboardingComplete':'"creator-ux-v1"','ui:videorc.whatsNewLastSeenVersion':json.dumps(v+'-beta.1'),'ui:videorc.captureConfig':json.dumps(cap),'ui:w42.proofMarker':'"kept"','stored_stream_credentials_scrubbed':'true','stored_stream_credentials_purged':'true'}.items():
    c.execute('INSERT INTO app_settings VALUES (?,?,?)',(k,x,now))
c.commit(); c.close(); print('seeded',p)

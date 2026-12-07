"""Godot private Chromium default/temporary/alternate profile acceptance."""
import argparse,json,os,sys
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from threading import Thread
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / d) for d in ("tests/godot",)]
import test_dashboard as dashboard

def main():
 parser=argparse.ArgumentParser(description=__doc__)
 parser.add_argument('--evidence',type=Path,required=True)
 args=parser.parse_args();args.evidence=args.evidence.resolve()
 args.evidence.mkdir(parents=True,exist_ok=False)
 original=dashboard.configure_owner
 def configure(case,env,directory):
  original(case,env,directory)
  env['GRAFFITTY_TEST_EVIDENCE']=str(args.evidence)
  env['GRAFFITTY_TEST_PROFILE_URL']=f'http://127.0.0.1:{server.server_port}/'
  if os.environ.get('GRAFFITTY_CHROMIUM_HOST'):env['GRAFFITTY_CHROMIUM_HOST']=os.environ['GRAFFITTY_CHROMIUM_HOST']
 dashboard.configure_owner=configure
 template=next(c for c in dashboard.cases() if c['suite']=='windows' and c['name']=='powershell-7')
 shell='pwsh.exe' if os.name=='nt' else '/bin/sh'
 case=dict(template,suite='integration',name='desktop-defaults',platforms=[],shell=shell,timeout_seconds=300,
  replay=ROOT/'tests/llm-e2e/suites/godot/integration/replays/desktop-defaults.gd',
  server_config='[chromium]\nprofile='+json.dumps(str(args.evidence/'default-profile'))+'\n')
 origin = args.evidence / 'origin'
 origin.mkdir()
 (origin / 'index.html').write_text(
     '<!doctype html><body style="background:#183044;color:white;font:28px sans-serif">'
     '<h1>Private profile acceptance</h1><p id="marker">Loading</p>', encoding='utf-8')
 with ThreadingHTTPServer(('127.0.0.1', 0), partial(SimpleHTTPRequestHandler, directory=origin)) as server:
  worker = Thread(target=server.serve_forever)
  worker.start()
  try:
   result=dashboard.test_one(case,'',headful=True)
  finally:
   server.shutdown()
   worker.join()
 (args.evidence/'report.json').write_text(json.dumps(result,indent=2),encoding='utf-8')
 print(json.dumps(result,indent=2));return {'pass':0,'not_applicable':2,'blocked':2}.get(result['status'],1)
if __name__=='__main__':sys.exit(main())

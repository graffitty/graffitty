"""Private notification delivery adapter: records requests; never calls OS UI/audio.

Speaks the shared helper's protocol: `{"show": request}` and `{"close": id}`
lines in, one `{"native_id", ...}` line out per notification.
"""
import json
from pathlib import Path
import queue
import sys
import threading
import time

directory=Path(sys.argv[1])
commands=queue.Queue()
def read():
    for line in sys.stdin: commands.put(json.loads(line))
    commands.put(None)
threading.Thread(target=read,daemon=True).start()
shown={}
def finish(native_id,result):
    shown.pop(native_id,None)
    print(json.dumps(dict(result,native_id=native_id)),flush=True)
while True:
    try:
        command=commands.get(timeout=.02)
        if command is None: break
        if 'show' in command:
            request=command['show']
            (directory/(request['native_id']+'.json')).write_text(json.dumps(request),encoding='utf-8')
            shown[request['native_id']]=(request,time.monotonic())
        elif command.get('close') in shown: finish(command['close'],{'clicked':False})
    except queue.Empty:
        pass
    for native_id,(request,started) in list(shown.items()):
        response=directory/(native_id+'.response.json')
        if response.exists(): finish(native_id,json.loads(response.read_text(encoding='utf-8')))
        elif request['timeout']>0 and (time.monotonic()-started)*1000>=request['timeout']: finish(native_id,{'clicked':False})

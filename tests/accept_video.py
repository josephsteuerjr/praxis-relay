"""Offline video-read acceptance with real FFmpeg and a loopback chat fixture."""
import base64
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import wave
import io

binary=Path(sys.argv[1]).resolve()
assert binary.is_file()
calls=[]
vfr=False
class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self,*args): pass
    def do_POST(self):
        assert self.path=='/v1/chat/completions'
        assert self.headers['Authorization']=='Bearer local-test'
        data=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        calls.append(data)
        index=len(calls)
        if vfr:
            # One read over the whole clip at 1 fps, then the final answer.
            if index==1:
                args=dict(video_id='clip',start_seconds=0,end_seconds=5,fps=1,width=320)
                call=dict(id='call_vfr',type='function',function=dict(name='video_read',arguments=json.dumps(args)))
                msg=dict(role='assistant',content=None,tool_calls=[call])
                finish='tool_calls'
            else:
                msg=dict(role='assistant',content='checked')
                finish='stop'
            b=json.dumps(dict(model=data['model'],choices=[dict(message=msg,finish_reason=finish)])).encode()
            self.send_response(200)
            self.send_header('Content-Type','application/json')
            self.send_header('Content-Length',str(len(b)))
            self.end_headers()
            self.wfile.write(b)
            return
        if index<3:
            args=dict(video_id='clip',start_seconds=0.5 if index==1 else 0.75,end_seconds=1.125 if index==1 else 1,fps=24 if index==1 else 8,width=320)
            call=dict(id=f'call_{index}',type='function',function=dict(name='video_read',arguments=json.dumps(args)))
            msg=dict(role='assistant',content=None,tool_calls=[call])
        else:
            msg=dict(role='assistant',content='checked')
        b=json.dumps(dict(model=data['model'],choices=[dict(message=msg,finish_reason='stop' if index==3 else 'tool_calls')])).encode()
        self.send_response(200)
        self.send_header('Content-Type','application/json')
        self.send_header('Content-Length',str(len(b)))
        self.end_headers()
        self.wfile.write(b)

with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler) as server:
    root=Path(tmp)
    threading.Thread(target=server.serve_forever,daemon=True).start()
    env=dict(os.environ,RELAY_CLIENT_KEY='local-test',RELAY_PORT=str(server.server_port),RELAY_AUTH_DIR=str(root/'unused'))
    video=root/'my clip 42.mp4'
    subprocess.run(['ffmpeg','-v','error','-nostdin','-f','lavfi','-i','testsrc2=size=320x192:rate=24:duration=2','-f','lavfi','-i','sine=frequency=660:duration=2','-c:v','mpeg4','-c:a','aac',video],check=True,timeout=30)
    try:
        for audio in (False,True):
            calls.clear()
            proc=subprocess.run([binary,'video-read','--json',*(['--audio'] if audio else []),video,'What happened?'],env=env,capture_output=True,timeout=75)
            assert proc.returncode==0,proc.stderr
            out=json.loads(proc.stdout)
            assert out['answer']=='checked' and out['video']['overview_seconds']==[0,0.5,1,1.5],out
            assert len(calls)==3 and len(out['reads'])==2
            for rec,indices in zip(out['reads'],(range(12,27),range(18,24,3))):
                pts=rec['timestamps_seconds']
                assert len(pts)==len(indices) and all(abs(t-i/24)<1e-6 for i,t in zip(indices,pts)),pts
            dense=[]
            for i,req in enumerate(calls):
                assert 'my clip' not in json.dumps(req) and req['model']=='gpt-6.3-astra'
                tool,=req['tools']
                assert tool['type']=='function' and tool['function']['name']=='video_read'
                parts=[p for m in req['messages'] if m['role']=='user' for p in m['content']]
                images=[p['image_url']['url'] for p in parts if p['type']=='image_url']
                assert len(images)==[4,19,6][i] and all(v.startswith('data:image/jpeg;base64,') for v in images)
                # showinfo precedes output sync: correct timestamps alone can hide duplicate JPEGs.
                if i==1:
                    dense=images[4:]
                    assert dense[6]!=dense[9]
                if i==2:
                    assert images[4:]==[dense[6],dense[9]],'Sparse JPEGs do not match source frames 18 and 21'
                sound=[p['input_audio'] for p in parts if p['type']=='input_audio']
                assert len(sound)==int(audio)
                if audio:
                    raw=base64.b64decode(sound[0]['data'])
                    with wave.open(io.BytesIO(raw)) as wav:
                        assert wav.getparams()[:3]==(1,2,16000) and 31500<=wav.getnframes()<=33000
                assert [m['tool_call_id'] for m in req['messages'] if m['role']=='tool']==[f'call_{k+1}' for k in range(i)]
            assert not (root/'unused').exists()
            print('PASS video-read, audio',audio,flush=True)
        # A clip with variable frame rate: a 3 s pause, then three frames 40 ms
        # apart, then 4 s and 5 s. Sampling [0,5) at 1 fps must take the first
        # frame of each second that has one (0, 3, 4), not the whole burst.
        imgs=root/'imgs';imgs.mkdir()
        for i in range(5):
            subprocess.run(['ffmpeg','-v','error','-nostdin','-f','lavfi','-i',f'color=c=0x{i:02x}{i*40:02x}{i*50:02x}:size=320x192:rate=25:duration=0.04','-frames:v','1',str(imgs/f'{i}.png')],check=True,timeout=30)
        listing=root/'list.txt'
        listing.write_text(''.join(f"file '{(imgs/f'{i}.png').as_posix()}'\nduration {d}\n" for i,d in enumerate([3.0,0.04,0.04,0.92,1.0]))+f"file '{(imgs/'4.png').as_posix()}'\n")
        vfr_file=root/'vfr.mp4'
        subprocess.run(['ffmpeg','-v','error','-nostdin','-f','concat','-safe','0','-i',str(listing),'-fps_mode','passthrough','-c:v','libx264','-pix_fmt','yuv420p',str(vfr_file)],check=True,timeout=30)
        calls.clear()
        vfr=True
        proc=subprocess.run([binary,'video-read','--json',str(vfr_file),'What happened?'],env=env,capture_output=True,timeout=75)
        assert proc.returncode==0,proc.stderr
        out=json.loads(proc.stdout)
        assert out['answer']=='checked' and out['video']['duration_seconds']>=5,out
        assert len(calls)==2 and len(out['reads'])==1,out
        # One frame per second that has one: the burst 3.0/3.04/3.08 yields only its first frame.
        assert out['reads'][0]['timestamps_seconds']==[0,3,4],out['reads'][0]
        vfr=False
        print('PASS video-read, variable frame rate clip',flush=True)
    finally:
        server.shutdown()

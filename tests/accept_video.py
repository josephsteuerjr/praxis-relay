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
calls = []


def window(start, end, fps):
    return dict(video_id='clip', start_seconds=start, end_seconds=end, fps=fps, width=320)

windows = [window(0.5, 1.125, 24), window(0.75, 1, 8)]

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self,*args): pass
    def do_POST(self):
        assert self.path=='/v1/chat/completions'
        assert self.headers['Authorization']=='Bearer local-test'
        data=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        calls.append(data)
        index=len(calls)
        if index <= len(windows):
            args = windows[index - 1]
            call=dict(id=f'call_{index}',type='function',function=dict(name='video_read',arguments=json.dumps(args)))
            msg=dict(role='assistant',content=None,tool_calls=[call])
        else:
            msg=dict(role='assistant',content='checked')
        b=json.dumps(dict(model=data['model'],choices=[dict(message=msg,finish_reason='stop' if index > len(windows) else 'tool_calls')])).encode()
        self.send_response(200)
        self.send_header('Content-Type','application/json')
        self.send_header('Content-Length',str(len(b)))
        self.end_headers()
        self.wfile.write(b)

def ffmpeg(*args, data=None):
    return subprocess.run(['ffmpeg', '-v', 'error', '-nostdin', *args],
                          input=data, stdout=subprocess.PIPE, check=True, timeout=30).stdout

def read_once(path, start, end, fps):
    windows[:] = [window(start, end, fps)]
    calls.clear()
    proc = subprocess.run([binary, 'video-read', '--json', path, 'What happened?'],
                          env=env, capture_output=True, timeout=75)
    assert proc.returncode == 0, (path, proc.stderr)
    out = json.loads(proc.stdout)
    assert out['answer'] == 'checked' and len(calls) == 2 and len(out['reads']) == 1, out
    pts = out['reads'][0]['timestamps_seconds']
    images = [part['image_url']['url'] for msg in calls[-1]['messages'] if msg['role'] == 'user'
              for part in msg['content'] if part['type'] == 'image_url']
    detail = images[len(out['video']['overview_seconds']):]
    assert len(detail) == len(pts) <= 16 and pts == sorted(set(pts)), out
    assert all(start <= t < end for t in pts), pts
    return out['video'], pts, detail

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
        meta, pts, _ = read_once(vfr_file, 0, 5, 1)
        assert meta['duration_seconds'] >= 5 and pts == [0, 3, 4], (meta, pts)
        print('PASS video-read, variable frame rate clip', flush=True)

        # Empty windows are recoverable. The same conversation must accept
        # a second request, even when no frame reached the JPEG encoder.
        windows[:] = [window(0.25, 1.75, 1), window(3, 4, 1)]
        calls.clear()
        proc = subprocess.run([binary, 'video-read', '--json', vfr_file, 'What happened?'],
                              env=env, capture_output=True, timeout=75)
        assert proc.returncode == 0, proc.stderr
        out = json.loads(proc.stdout)
        assert out['answer'] == 'checked' and len(calls) == 3, out
        receipt, = [m for m in calls[1]['messages'] if m['role'] == 'tool']
        assert receipt['tool_call_id'] == 'call_1' and 'No frame' in json.loads(receipt['content'])['error']
        assert len(out['reads']) == 1 and out['reads'][0]['timestamps_seconds'] == [3], out
        print('PASS video-read, empty interval followed by a successful read', flush=True)

        # One white frame in a black clip. Check its actual JPEG as well as PTS.
        for rate, ext, flash, fps in [(25, 'mp4', 3, 24), (24, 'mkv', 5, 24), (30, 'mkv', 3, 30)]:
            clip = root / f'flash{rate}.{ext}'
            ffmpeg('-f', 'lavfi', '-i', f'color=black:s=160x120:r={rate}:d=2',
                   '-vf', f"drawbox=c=white:t=fill:enable='eq(n,{flash})'",
                   '-c:v', 'libx264', '-bf', '0', clip)
            _, pts, images = read_once(clip, 0, 15 / fps, fps)
            expected = [i / rate for i in (range(15) if rate == fps else [0, *range(2, 16)])]
            assert len(pts) == 15 and all(abs(t - e) <= 0.000501 for t, e in zip(pts, expected)), pts
            jpeg = images[expected.index(flash / rate)]
            pixel = ffmpeg('-i', 'pipe:0', '-vf', 'scale=1:1', '-pix_fmt', 'gray', '-f', 'rawvideo',
                           'pipe:1', data=base64.b64decode(jpeg.split(',')[1]))
            assert len(pixel) == 1 and pixel[0] > 190, (clip, pts, pixel)
            if rate == 25:
                # The flash at 120 ms opens the second slot. Moving the
                # boundary 10 us later puts that frame back in the first.
                for start, second in [(0.01999, 0.12), (0.02, 0.12), (0.02001, 0.16)]:
                    _, boundary, frames = read_once(clip, start, start + 0.2, 10)
                    assert boundary == [0.04, second], boundary
                    assert (frames[1] == jpeg) == (second == 0.12), boundary
            if ext == 'mkv':
                # A rounded-up starting PTS and a rounded-down next PTS
                # can make successive frames almost one full tick too close.
                first = 1 if rate == 24 else 2
                start = round(first / rate, 3)
                _, shifted, _ = read_once(clip, start, start + 15 / fps, fps)
                assert shifted == [round(i / rate, 3) for i in range(first, first + 15)], shifted
            if rate == 30:
                # The input seek/duration can round to 0 and 500 ms. Both
                # 0.033 and 0.500 belong to this half-open request.
                _, shifted, _ = read_once(clip, 0.0004, 0.5004, fps)
                assert shifted == [round(i / rate, 3) for i in range(1, 16)], shifted
            print(f'PASS video-read, {ext} {rate} to {fps} fps, flash visible', flush=True)

        # 0.115 + 3 / 24 is exactly the timestamp of source frame 6.
        boundary_clip = root / 'boundary.mp4'
        ffmpeg('-f', 'lavfi', '-i', 'color=black:s=160x120:r=25:d=2',
               '-vf', "drawbox=c=white:t=fill:enable='eq(n,6)'",
               '-c:v', 'libx264', '-bf', '0', boundary_clip)
        _, pts, images = read_once(boundary_clip, 0.115, 0.26, 24)
        assert pts == [0.12, 0.16, 0.2, 0.24], pts
        assert images[-1] != images[-2]
        print('PASS video-read, exact boundary at 25 to 24 fps', flush=True)

        # Coarse clocks also occur on short animations. A 30 fps GIF
        # can report a 100/3 average even though its frame cadence is 30.
        for rate, ext in [(30, 'gif'), (24, 'mp4')]:
            coarse = root / f'coarse.{ext}'
            codec = (['-loop', '-1', '-fps_mode', 'passthrough'] if ext == 'gif' else
                     ['-c:v', 'libx264', '-bf', '0', '-video_track_timescale', '100'])
            ffmpeg('-f', 'lavfi', '-i', f'color=black:s=160x120:r={rate}:d=2',
                   '-vf', "drawbox=c=white:t=fill:enable='eq(n,1)'", *codec, coarse)
            _, pts, images = read_once(coarse, 0, 15 / rate, rate)
            assert len(pts) == 15 and pts[1] == round(1 / rate, 2), pts
            assert images[0] != images[1] and images[1] != images[2]
            print(f'PASS video-read, {ext} centisecond clock at {rate} fps', flush=True)

        # The stream's base rate may differ from the average the model sees.
        # A 60 fps clip on a 100 Hz clock puts frame 2 at 30 ms. Also read
        # a 29.97 fps source with a request rounded up to 30.
        for rate, scale, requested, flash in [('60', 100, 60, 2), ('30000/1001', 1000, 30, 1)]:
            clip = root / f'rounded{scale}.mp4'
            ffmpeg('-f', 'lavfi', '-i', f'color=black:s=160x120:r={rate}:d=2',
                   '-vf', f"drawbox=c=white:t=fill:enable='eq(n,{flash})'",
                   '-c:v', 'libx264', '-bf', '0', '-video_track_timescale', str(scale), clip)
            meta, pts, images = read_once(clip, 0, 15 / requested, requested)
            assert round(meta['average_fps']) == requested and len(pts) == 15, (meta, pts)
            assert pts[flash] == (0.03 if requested == 60 else 0.033), pts
            assert images[flash] != images[flash - 1] and images[flash] != images[flash + 1]
            print(f'PASS video-read, {rate} at {requested} fps with clock 1/{scale}', flush=True)

        # Reading at the native rate can produce more frames than slots.
        # Give the last occupied slot a white flash and check its actual JPEG.
        # Neither expected sequence is truncated to ceil(duration * fps).
        missed = []
        for ext, rate, start, end, flash, scale, ticks in [
            ('mkv', 30, 0.067, 0.1336, 4, 1000, [67, 100, 133]),
            ('mp4', 24, 0.1, 0.725, 17, 30,
             [3, 4, 5, 6, 8, 9, 10, 11, 13, 14, 15, 16, 18, 19, 20, 21]),
        ]:
            clip = root / f'last-slot.{ext}'
            clock = ['-video_track_timescale', str(scale)] if ext == 'mp4' else []
            ffmpeg('-f', 'lavfi', '-i', f'color=black:s=160x120:r={rate}:d=2',
                   '-vf', f"drawbox=c=white:t=fill:enable='eq(n,{flash})'",
                   '-c:v', 'libx264', '-bf', '0', *clock, clip)
            meta, pts, images = read_once(clip, start, end, rate)
            expected = [round(t / scale, 6) for t in ticks]
            assert meta['average_fps'] == rate
            last = ffmpeg('-i', 'pipe:0', '-vf', 'scale=1:1', '-pix_fmt', 'gray', '-f', 'rawvideo',
                          'pipe:1', data=base64.b64decode(images[-1].split(',')[1]))
            if pts != expected or len(last) != 1 or last[0] <= 190:
                missed.append((ext, pts, expected, list(last)))
            else:
                print(f'PASS video-read, {ext} last occupied slot at {pts[-1]} s', flush=True)
        # 17 frames for 16 slots. Keep the first frame of the last slot
        # even if this means dropping a rounded neighbour earlier on.
        clip = root / 'overflow.mp4'
        ffmpeg('-f', 'lavfi', '-i', 'color=black:s=160x120:r=90:d=2',
               '-vf', "drawbox=c=white:t=fill:enable='eq(n,21)'",
               '-c:v', 'libx264', '-bf', '0', '-video_track_timescale', '100', clip)
        _, pts, images = read_once(clip, 0.06, 0.235, 90)
        ticks = [6, 7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 18, 19, 20, 21, 22, 23]
        first = {}
        for t in ticks:
            first.setdefault((t - 6) * 90 // 100, t / 100)
        assert len(pts) == 16 and set(first.values()) <= set(pts) <= {t / 100 for t in ticks}, pts
        assert pts[-1] == 0.23 and images[-1] != images[-2]
        print('PASS video-read, occupied slots have priority at the 16-frame limit', flush=True)
        assert not missed, missed

        # Two WebM files with the same VP9 frames. Replace the optional 40 ms
        # DefaultDuration element with equal-length EBML Void to produce 0/0.
        webm = root / 'variable.webm'
        ffmpeg('-f', 'lavfi', '-i', 'testsrc2=s=160x120:r=25:d=3',
               '-vf', "select='not(mod(n,3))+not(mod(n,8))'", '-fps_mode', 'vfr',
               '-write_crc32', '0', '-c:v', 'libvpx-vp9', webm)
        raw = webm.read_bytes()
        duration = bytes.fromhex('23e3838402625a00')
        assert raw.count(duration) == 1
        unknown = root / 'unknown.webm'
        unknown.write_bytes(raw.replace(duration, bytes.fromhex('ec86000000000000')))
        meta, known_pts, known_images = read_once(webm, 0, 1, 8)
        assert meta['average_fps'] == 25
        meta, pts, images = read_once(unknown, 0, 1, 8)
        assert meta['average_fps'] is None and len(pts) > 1, (meta, pts)
        assert (known_pts, known_images) == (pts, images), (known_pts, pts)
        print('PASS video-read, WebM with and without a reported rate', flush=True)

        # An actual static picture track has frames. An attached cover is not a clip.
        still = root / 'still.mp4'
        ffmpeg('-f', 'lavfi', '-i', 'color=blue:s=160x120:r=5:d=2',
               '-f', 'lavfi', '-i', 'sine=d=2', '-map', '1:a', '-map', '0:v',
               '-c:a', 'aac', '-c:v', 'mpeg4', still)
        _, pts, _ = read_once(still, 0, 1, 5)
        assert pts == [0, 0.2, 0.4, 0.6, 0.8], pts
        cover = root / 'cover.m4a'
        ffmpeg('-i', still, '-map', '0:a', '-map', '0:v', '-c:a', 'copy', '-c:v', 'mjpeg',
               '-frames:v', '1', '-disposition:v', 'attached_pic', cover)
        calls.clear()
        proc = subprocess.run([binary, 'video-read', '--json', cover, 'What happened?'],
                              env=env, capture_output=True, timeout=75)
        assert proc.returncode != 0 and b'No video track' in proc.stderr and not calls, proc.stderr
        print('PASS video-read, static video accepted and audio cover excluded', flush=True)
    finally:
        server.shutdown()

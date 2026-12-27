from pathlib import Path
import struct, sys, hashlib, tempfile, shutil, urllib.request as http, urllib.error, subprocess as sp, json, secrets, base64, socket, time, os
if len(sys.argv)!=2: raise SystemExit("Pass a short local video with audio to test.")
root=Path(__file__).resolve().parents[1]/"target"
fixture=Path(sys.argv[1]).resolve()
if not fixture.is_file() or fixture.stat().st_size>16*1024*1024: raise SystemExit("Use a local audio/video clip under 16 MiB.")
with tempfile.TemporaryDirectory(dir=root) as d:
    cache=Path(d)
    file=cache/"episode.mkv"
    shutil.copyfile(fixture,file)
    data=file.read_bytes()
    pcs=b''.join(hashlib.sha1(data[i:i+16384]).digest() for i in range(0,len(data),16384))
    info=b'd6:lengthi%d e4:name11:episode.mkv12:piece lengthi16384e6:pieces%d:'%(len(data),len(pcs))+pcs+b'e'
    info=info.replace(b' e4:name',b'e4:name',1)
    tracker=socket.socket(socket.AF_INET,socket.SOCK_DGRAM)
    tracker.bind(("127.0.0.1",0))
    tracker.settimeout(6)
    url=f"udp://127.0.0.1:{tracker.getsockname()[1]}/announce".encode()
    raw=b'd8:announce%d:'%len(url)+url+b'4:info'+info+b'e'
    hashid=hashlib.sha1(info).hexdigest()
    with socket.socket() as s:s.bind(('127.0.0.1',0));port=s.getsockname()[1]
    user='nen:'+secrets.token_hex(24);base=f'http://127.0.0.1:{port}'
    auth={'Authorization':'Basic '+base64.b64encode(user.encode()).decode()}
    def call(path,body=None,extra={}):
        return http.urlopen(http.Request(base+path,data=body,headers={**auth,**extra}),timeout=5).read()
    env = {k:v for k,v in os.environ.items() if not k.startswith('RQBIT_')}
    env['RQBIT_HTTP_BASIC_AUTH_USERPASS'] = user
    c = sp.Popen([
        root/'installer-project/payload/rqbit.exe', '--disable-tcp-listen',
        '--worker-threads', '2', '--listen-ip', '127.0.0.1',
        '--disable-upnp-port-forward', '--disable-dht', '--disable-lsd',
        '--disable-dht-persistence', '--http-api-listen-addr', f'127.0.0.1:{port}',
        'server', 'start', '--disable-persistence', cache,
    ], env=env, stdout=sp.DEVNULL, stderr=sp.DEVNULL, creationflags=sp.CREATE_NO_WINDOW)
    try:
        for i in range(60):
            try:call('/torrents');break
            except OSError:time.sleep(.15)
        else: raise RuntimeError("Fixture engine failed to start")
        try:http.urlopen(base+'/torrents');raise AssertionError('missing auth')
        except urllib.error.HTTPError as e:assert e.code==401
        v=json.loads(call('/torrents?list_only=true',raw))
        assert v['details']['info_hash']==hashid
        v=json.loads(call('/torrents?overwrite=true&only_files=0',raw))
        assert v['details']['info_hash']==hashid
        # Answer the real helper's tracker requests on loopback. No external peers.
        connect, addr = tracker.recvfrom(1024)
        magic, action, tid = struct.unpack("!QII", connect)
        assert magic == 0x41727101980 and action == 0
        tracker.sendto(struct.pack("!IIQ", 0, tid, 234), addr)
        announce, peer = tracker.recvfrom(1024)
        conn, action, tid = struct.unpack("!QII", announce[:16])
        assert peer == addr and conn == 234 and action == 1
        assert announce[16:36] == bytes.fromhex(hashid)
        tracker.sendto(struct.pack("!IIIII", 1, tid, 3600, 0, 0), peer)
        time.sleep(.25)
        query = f"""
        $tcp = @(Get-NetTCPConnection -State Listen -OwningProcess {c.pid} -ErrorAction SilentlyContinue)
        $udp = @(Get-NetUDPEndpoint -OwningProcess {c.pid} -ErrorAction SilentlyContinue)
        if ($tcp.Count -ne 1 -or $tcp[0].LocalAddress -ne '127.0.0.1' -or
            $tcp[0].LocalPort -ne {port} -or $udp.Count -ne 0) {{throw 'Unexpected network listener'}}
        """
        sp.run(['powershell.exe','-NoProfile','-NonInteractive','-Command',query],check=True,
               creationflags=sp.CREATE_NO_WINDOW, timeout=30)
        print("PASS outbound tracker, no idle UDP socket, only authenticated loopback TCP")
        stream=f'/torrents/{hashid}/stream/0'
        assert call(stream,None,{'Range':'bytes=128-639'})==data[128:640]
        stats=json.loads(call(f'/torrents/{hashid}/stats/v1'))
        assert stats['finished'] and stats['progress_bytes']==stats['total_bytes']==len(data)
        proc=sp.run([root/'installer-project/payload/mpv.exe','--no-config','--idle=no','--keep-open=no','--vo=null','--ao=null','--mute=yes','--volume=0','--force-window=no','--start=1','--length=1','--ytdl=no','--cache=no','--no-terminal','--',base.replace('http://','http://'+user+'@')+stream],timeout=35,creationflags=sp.CREATE_NO_WINDOW)
        assert proc.returncode==0,proc.returncode
        print('Authenticated torrent selection, range seek and silent headless mpv decoding passed.')
    finally:tracker.close();c.terminate();c.wait()

import http.server,html,urllib.parse
last=''
class H(http.server.SimpleHTTPRequestHandler):
    def do_POST(self):
        global last
        body=self.rfile.read(int(self.headers['content-length'])).decode()
        last=self.headers.get('origin','-')+'\n'+'\n'.join(f'{k} = {v}' for k,v in urllib.parse.parse_qsl(body))
        self.send_response(303); self.send_header('Location','/beranda'); self.send_header('Set-Cookie','sesi=1; HttpOnly; SameSite=Lax'); self.end_headers()
    def do_GET(self):
        if self.path!='/beranda': return super().do_GET()
        t=('<title>Beranda</title><body style="font-family:sans-serif"><h1>Selamat datang</h1><p>Cookie: '+html.escape(self.headers.get('cookie','-'))+'<pre>'+html.escape(last)+'</pre>').encode()
        self.send_response(200); self.send_header('Content-Type','text/html; charset=utf-8'); self.send_header('Content-Length',str(len(t))); self.end_headers(); self.wfile.write(t)
http.server.ThreadingHTTPServer(('',8000),H).serve_forever()

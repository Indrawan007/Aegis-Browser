import re,subprocess
h=open('k.html',errors='replace').read()
i=h.index('Umat Katolik Labuan') if 'Umat Katolik Labuan' in h else h.index('Trending')
m=[x.start() for x in re.finditer(r'<img[^>]*crops?/[^>]*740x[^>]*>',h)]
for a in m[1:4]: print('CARD',h[a-900:a+700]); break
c=''
for u in re.findall(r'<link[^>]*href="([^"]*\.css[^"]*)"',h):
    try: c+=subprocess.run(['curl','-sL','--compressed',u if u.startswith('http') else 'https:'+u],capture_output=True,text=True).stdout
    except Exception as e: print(e)
c+=''.join(re.findall(r'<style[^>]*>(.*?)</style>',h,re.S))
print(len(c))
names=set(re.findall(r'class="([^"]*)"',' '.join(h[a-500:a+200] for a in m[1:4])))
names={n for x in names for n in x.split()}
print(names)
for r in re.findall(r'[^{}]*\{[^{}]*\}',c):
    if any('.'+n in r.split('{')[0] for n in names) and re.search(r'img|img|height|aspect|opacity|object|background',r): print('R',r.strip()[:260])

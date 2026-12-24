import re
h=open('k.html',errors='replace').read()
for x in re.findall(r'<script[^>]*src=[^>]*>',h)[:30]: print('S',x[:200])
for m in list(re.finditer(r'(?i)jquery',h))[:6]: print('J',m.start(),h[max(0,m.start()-80):m.start()+120])
for x in re.findall(r'<img[^>]*>',h)[25:33]: print('I',x[:330])
for m in list(re.finditer(r'\$\(',h))[:3]: print('D',m.start(),h[m.start()-200:m.start()+150])

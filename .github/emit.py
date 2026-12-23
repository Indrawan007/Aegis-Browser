import re,sys
t=open(sys.argv[2],errors="replace").read()
if len(sys.argv)>3: t="\n\n".join(b for b in re.split(r"\n\s*\n",t) if not b.startswith(sys.argv[3]))
for n,i in enumerate(range(0,min(len(t),30000),3000)):
    print(f"::notice title={sys.argv[1]}-{n}::"+t[i:i+3000].replace("%","%25").replace("\r","").replace("\n","%0A"))

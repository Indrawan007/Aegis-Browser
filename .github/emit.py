import sys
o=int(sys.argv[3]) if len(sys.argv)>3 else 0
t=open(sys.argv[2],errors="replace").read()[o*27000:(o+1)*27000]
for n,i in enumerate(range(0,len(t),3000)):
    print(f"::notice title={sys.argv[1]}-{n}::"+t[i:i+3000].replace("%","%25").replace("\r","").replace("\n","%0A"))

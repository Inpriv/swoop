"""Checks highlight sizes against what the browser says it drew. Run fit.mjs first,
and build the example: cargo build --release --example fit -p swoop-core"""
import json,subprocess as sp,sys,random
from PIL import Image,ImageDraw
random.seed(3); bad=n=0; T=json.load(open('/tmp/fit.json')); slow=0
for s in (1,2):
    im=Image.open(f'/tmp/fit{s}.png').convert('RGB'); W,H=im.size; r,g,b=im.split(); open('/tmp/fit.raw','wb').write(Image.merge('RGBX',(b,g,r,Image.new('L',im.size))).tobytes()) if 0 else open('/tmp/fit.raw','wb').write(Image.merge('RGBA',(b,g,r,Image.new('L',im.size))).tobytes())
    q=[];d=ImageDraw.Draw(im)
    for t in T:
        for k in range(24):
            # Models land near the middle, not on it.
            fx,fy=(.5,.5) if k==0 else (random.uniform(.12,.88),random.uniform(.25,.75)); q.append((t,(t['x']+t['w']*fx)*s,(t['y']+t['h']*fy)*s))
    # Beside the words on an outlined button.
    for t in T:
        if t['t'] in('Cancel','Swap','Log in'): q+=[(t,(t['x']+t['w']*f)*s,(t['y']+t['h']*.5)*s) for f in (.1,.2,.8,.9)]
    out=sp.run(['target/release/examples/fit','/tmp/fit.raw',str(W),str(H)],input='\n'.join(f'{x/W} {y/H} {t["k"]}' for t,x,y in q),capture_output=True,text=True).stdout.split('\n')
    miss={}
    for (t,x,y),o in zip(q,out):
        n+=1; v=o.split(); slow=max(slow,float(v[-1]))
        if v[0]=='none': miss.setdefault(t['t'],[]).append('none'); continue
        X,Y,w,h=[float(a)/s for a in v[:4]]
        # Text is judged by its ink, which is shorter than its line box.
        e=4; okx=abs(X-t['x'])<=e and abs(X+w-t['x']-t['w'])<=e; oky=(abs(Y-t['y'])<=e and abs(Y+h-t['y']-t['h'])<=e) if t['solid'] else (Y>=t['y']-2 and Y+h<=t['y']+t['h']+3 and h>=t['h']*.38)
        if not(okx and oky): miss.setdefault(t['t'],[]).append((round(X-t['x']),round(Y-t['y']),round(w-t['w']),round(h-t['h'])))
        d.rectangle([X*s,Y*s,(X+w)*s,(Y+h)*s],outline=(255,0,90) if not(okx and oky) else (0,160,90),width=s)
    for k,v in miss.items(): print(f'{s}x  {k:26s} {len(v)} off, e.g. {v[:3]}'); bad+=len(v)
    im.save(f'/tmp/fitout{s}.png')
print(f'{n-bad} of {n} right, slowest {slow:.0f} ms'); sys.exit(bad>0)

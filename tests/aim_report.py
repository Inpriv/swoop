import json,sys
r=[json.loads(l) for l in open(sys.argv[1]) if l.startswith('{')]
ms=sorted(x['ms'] for x in r if x.get('ms')); off=[x['off_px'] for x in r]
print('hits',sum('hit' in x for x in r),'misses',sum('miss' in x for x in r),'| ms/target: median',ms[len(ms)//2],'p90',ms[int(len(ms)*.9)],'| worst offset px',max(off))

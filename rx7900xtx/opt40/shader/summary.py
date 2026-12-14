"""Summarize observed coverage separately from static ISA differences."""
from collections import Counter
from prepare import read, work

ranks=read(work/'rank.csv')
selection=read(work/'selection.csv')
all_tested={r['shader'] for r in ranks if r['decision']=='test'}
out={r['key'] for r in read(work/'runtime.csv')}
approved=[r for r in selection if r['status']=='approved']
if not __debug__:raise RuntimeError('Do not disable assertions')
assert {r['file'][:16] for r in approved} == out
assert {r['file'][:16] for r in selection} == all_tested
print('ranked',len(ranks),'tested',len(selection),'selection',dict(Counter(r['status'] for r in selection)))
print('removed',sum(int(r['removed'])for r in approved),
      'reduced_vgpr',sum(int(r['vgpr_after'])<int(r['vgpr_before']) for r in approved))
old,new=(sum(int(r['isa_'+k])for r in approved)for k in ('before','after'))
print('static_isa_bytes',old,new,'decrease_pct',round(100*(old-new)/old,3))
for num in (25,30):
    k='ranked_ms_per_frame_'+str(num)
    ms=sum(float(r[k]) for r in ranks if r['shader'] in out)
    total=sum(float(r[k]) for r in ranks)
    print('Opt'+str(num),'ranked_compute_ms',round(total,4),'approved_ms',round(ms,4),
          'ranked_compute_coverage_pct',round(100*ms/total,3),'(baseline, not savings)')

#!/usr/bin/env python3
"""Summarize installed Apple Espresso resources without copying model data.

Requires macOS libcompression. Writes compact hashes and structural summaries.
Usage: python3 tools/inspect_espresso_resources.py --output /tmp/resources.json
"""
from pathlib import Path
import ctypes,json,collections,re,hashlib,subprocess,argparse
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument("--output",type=Path,required=True)
parser.add_argument("--samples",type=Path,default=Path("research/local/2026-12-15-midpoint"))
args=parser.parse_args()
if args.output.exists(): parser.error("Output exists; choose a new path")
args.output.parent.mkdir(parents=True,exist_ok=True)
lib=ctypes.CDLL('/usr/lib/libcompression.dylib'); fn=lib.compression_decode_buffer;fn.restype=ctypes.c_size_t;fn.argtypes=[ctypes.c_void_p,ctypes.c_size_t,ctypes.c_void_p,ctypes.c_size_t,ctypes.c_void_p,ctypes.c_int]
sha=lambda b:hashlib.sha256(b).hexdigest()
def decode(b):
 if len(b)<32 or b[:4]!=b'pbze' or b[28:32] not in (b'bvx2', b'bvxn'):
  raise ValueError('Unrecognized graph wrapper or compression block')
 declared=int.from_bytes(b[12:20],'big')
 payload_size=int.from_bytes(b[20:28],'big')
 if not 0<declared<=4_000_000 or payload_size!=len(b)-28:
  raise ValueError('Graph exceeds 4MB bound or wrapper payload size is inconsistent')
 buf=ctypes.create_string_buffer(declared);src=ctypes.create_string_buffer(b[28:]);n=fn(buf,len(buf),src,len(b)-28,None,0x801)
 if n!=declared: raise ValueError('Decompressed length differs from wrapper')
 txt=buf.raw[:n].decode(); clean,count=re.subn(r',(?=\s*[}\]])','',txt)
 return json.loads(clean),{'wrapper':'pbze','payload':'LZFSE stream (LZFSE or LZVN block)', 'block_magic':b[28:32].decode(),'payload_offset':28,'decoded_bytes':n,'decoded_sha256':sha(buf.raw[:n]),'trailing_commas_removed_for_json':count}
models={};files={};full={}
for fw in ['FRC','DeepVideoProcessingCore']:
 root=Path('/System/Library/PrivateFrameworks')/f'{fw}.framework/Versions/A/Resources'
 files[fw]=[];models[fw]=[];full[fw]={}
 for p in sorted(root.rglob('*')):
  if not p.is_file() or not p.parent.name.startswith('Networks'):continue
  b=p.read_bytes();entry={'path':str(p.relative_to(root)),'bytes':len(b),'sha256':sha(b)};files[fw].append(entry)
  if p.suffix not in ['.net','.shape']:continue
  d,dec=decode(b); entry['decoding']=dec; full[fw][p.name]=d
  if p.suffix!='.net':continue
  layers=d['layers'];convs=[x for x in layers if x['type'] in ['convolution','deconvolution']]
  models[fw].append({'path':entry['path'],'layer_count':len(layers),'operations':dict(collections.Counter(x['type'] for x in layers)),'convolution_weight_fields':dict(collections.Counter(k for x in convs for k in x if k in ['blob_weights_f16','blob_weights','quantization_lut_weights_blob','quantization_ranges_blob'])),'first_convolution':{k:convs[0][k] for k in ['K','C','Nx','Ny'] if k in convs[0]},'last_convolution':{k:convs[-1][k] for k in ['K','C','Nx','Ny'] if k in convs[-1]},'configuration_count':len(d.get('configurations',{})),'configuration_example_640x360':d.get('configurations',{}).get('landscape640x360'),'referenced_storage':d.get('storage'),'storage_file_present':(p.parent/d.get('storage','')).is_file()})
def normalize(layers):
 return [{k:v for k,v in l.items() if not (k.startswith('blob_') or k.startswith('quantization_') or k in ['debug_info','weights'])} for l in layers]
pairs=[]
for e in files['DeepVideoProcessingCore']:
 name=Path(e['path']).name;frcname=name.replace('_rev2','');found=next((f for f in files['FRC'] if Path(f['path']).name==frcname),None)
 if not found:continue
 row={'frc_path':found['path'],'dvp_path':e['path'],'identical_file_sha256':found['sha256']==e['sha256'],'frc_bytes':found['bytes'],'dvp_bytes':e['bytes']}
 if name.endswith('.net'):
  a=full['FRC'][frcname];b=full['DeepVideoProcessingCore'][name];row['same_layers_ignoring_weight_storage_and_debug']=normalize(a['layers'])==normalize(b['layers']);row['same_configurations']=a.get('configurations')==b.get('configurations')
 pairs.append(row)
base=args.samples;samples=[]
patterns=['estimateTwoWayFlowFromFirstFeatures','SynthesisGridNet synthesizeFrame','Synthesis filterGridNetOutput','Synthesis warpFeaturesPerLayer','Synthesis forwardWarpForLevel','Synthesis createFeaturePyramid','Forwarp encodeBlendTexturesToCommandBuffer','GenericFlow preProcessHomography','ImageReg registerImage0','VEOpticalFlowEstimator flowAdaptation','FrameSynthesis createConsistencyMap','FlowConsistency encodeToCommandBuffer','FrameSynthesis synthesizeImageWithFlowSplatting','FrameSynthesis encodeWarpPyramid','FRCPyramid encodeLayerBlend','OFBackwarp encodeBackwarpLossWithFlowMagnitude','VEOpticalFlow estimateFlowFromFirstFeatures']
for name in ['transcoder-sample.txt','vt-worker-sample.txt']:
 p=base/name
 if not p.is_file(): continue
 b=p.read_bytes();seen=set();entries=[]
 for n,line in enumerate(b.decode().splitlines(),1):
  for pattern in patterns:
   if pattern in line and pattern not in seen:seen.add(pattern);entries.append({'line':n,'text':line});break
 samples.append({'path':str(p),'sha256':sha(b),'selected_lines':entries,'searches':{term:len(re.findall(term,b.decode())) for term in ['SynthesisGridNet','synthesizeImageWithFlowSplatting','HomographyFlow']}})
result={'inspection_date':__import__('datetime').datetime.now(__import__('zoneinfo').ZoneInfo('Asia/Manila')).date().isoformat(),'os':subprocess.check_output(['sw_vers'],text=True),'method':'Read installed resource bytes. Decode pbze LZFSE payloads at offset28 with /usr/lib/libcompression.dylib compression_decode_buffer algorithm0x801; require decompressed length match big-endian header bytes12:20. Parse JSON after removing trailing commas. Hash originals; no model bytes copied. Inspect existing 2026-12-15 successful runtime samples.','scope':'Static installed resources do not prove per-request runtime resource selection. Resource filename rev2 is not automatically public API Revision2. Sample absence is not exhaustive execution absence.','files':files,'graph_summaries':models,'normalized_name_pairs':pairs,'runtime_evidence':samples}
with args.output.open('x') as report:
 report.write(json.dumps(result,indent=2)+'\n')
for p in pairs:
 if p['frc_path'].endswith('.net') or p['identical_file_sha256']:print(p)

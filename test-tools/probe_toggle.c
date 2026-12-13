// Test-only: toggles ONLY a display with vendor 0xEEEE (the vdisplay helper). Never touches others.
#include <stdio.h>
#include <stdlib.h>
#include <dlfcn.h>
#include <unistd.h>
#include <CoreGraphics/CoreGraphics.h>
#include <ColorSync/ColorSync.h>
typedef CGError (*cfg_fn)(CGDisplayConfigRef, CGDirectDisplayID, bool);
typedef CGError (*list_fn)(uint32_t, CGDirectDisplayID*, uint32_t*);
static list_fn cgs_list;
static void dump(const char *tag){
  CGDirectDisplayID a[32]; uint32_t n=0;
  printf("[%s] online:", tag); CGGetOnlineDisplayList(32,a,&n); for(uint32_t i=0;i<n;i++) printf(" %u(act=%d)",a[i],CGDisplayIsActive(a[i]));
  printf(" | active:"); CGGetActiveDisplayList(32,a,&n); for(uint32_t i=0;i<n;i++) printf(" %u",a[i]);
  printf(" | CGSGetDisplayList:"); n=0; if(cgs_list && cgs_list(32,a,&n)==0) for(uint32_t i=0;i<n;i++) printf(" %u",a[i]);
  printf("\n");
}
static int toggle(cfg_fn f, CGDirectDisplayID id, bool on){
  CGDisplayConfigRef c; if(CGBeginDisplayConfiguration(&c)) return -1;
  CGError e=f(c,id,on); if(e){CGCancelDisplayConfiguration(c); return e;}
  return CGCompleteDisplayConfiguration(c,kCGConfigureForSession);
}
int main(int argc,char**argv){
  if(argc<2){fprintf(stderr,"usage: probe_toggle <id>\n");return 2;}
  CGDirectDisplayID id=(CGDirectDisplayID)strtoul(argv[1],0,10);
  cfg_fn f=(cfg_fn)dlsym(RTLD_DEFAULT,"CGSConfigureDisplayEnabled");
  cgs_list=(list_fn)dlsym(RTLD_DEFAULT,"CGSGetDisplayList");
  if(!f){puts("no symbol");return 1;}
  if(!(argc>2 && (argv[2][0]=='q' || argv[2][1]=='n')) && CGDisplayVendorNumber(id)!=0xEEEE){fprintf(stderr,"REFUSED: vendor %u is not test display\n",CGDisplayVendorNumber(id));return 3;}
  CFUUIDRef u=CGDisplayCreateUUIDFromDisplayID(id); CFStringRef s=u?CFUUIDCreateString(0,u):0;
  char buf[64]=""; if(s) CFStringGetCString(s,buf,64,kCFStringEncodingUTF8); printf("uuid=%s\n",buf);
  if(argc>2){ if(argv[2][0]=='q'){ printf("query: vendor=%u model=%u serial=%u\n",CGDisplayVendorNumber(id),CGDisplayModelNumber(id),CGDisplaySerialNumber(id)); dump("q"); return 0;} printf("%s -> %d\n",argv[2],toggle(f,id,argv[2][1]=='n')); usleep(800000); dump("after"); return 0; }
  dump("before");
  printf("disable -> %d\n",toggle(f,id,false)); usleep(1500000); dump("after-disable");
  printf("while disabled: vendor=%u model=%u serial=%u builtin=%d\n",CGDisplayVendorNumber(id),CGDisplayModelNumber(id),CGDisplaySerialNumber(id),CGDisplayIsBuiltin(id));
  u=CGDisplayCreateUUIDFromDisplayID(id); s=u?CFUUIDCreateString(0,u):0; buf[0]=0; if(s) CFStringGetCString(s,buf,64,kCFStringEncodingUTF8); printf("uuid while disabled=%s\n",buf);
  printf("enable -> %d\n",toggle(f,id,true)); usleep(1500000); dump("after-enable");
  return 0;
}

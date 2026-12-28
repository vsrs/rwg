#version 330 core
in vec2 local;
in vec2 uv;
flat in vec2 halfSize;
flat in vec4 corner;
flat in vec4 color;
flat in int kind;
flat in float width;
out vec4 outColor;
uniform sampler2D atlas;
uniform vec4 edges;
uniform vec4 sides[4];
uniform vec4 shadow;
uniform vec4 original;
uniform vec4 radii;
float distanceToBox(vec2 point,vec2 size,vec4 k){
    float r=point.x<0 ? (point.y<0?k.x:k.w) : (point.y<0?k.y:k.z);
    vec2 q=abs(point)-size+r;
    return length(max(q,0))+min(max(q.x,q.y),0)-r;
}
// Approximate the normal CDF. A CSS blur radius spans two standard
// deviations. Integrating both edges keeps narrow shadows translucent.
vec2 normalCDF(vec2 z){
    vec2 x=abs(z);
    vec2 t=1.0/(1.0+x*(0.196854+x*(0.115194+x*(0.000344+x*0.019527))));
    t*=t;
    return 0.5+0.5*sign(z)*(1.0-t*t);
}
void main(){
    if(kind==7){outColor=vec4(color.rgb*color.a,color.a);return;}
    if(kind==5){outColor=texture(atlas,uv)*color.a;return;}
    if(kind==1){
        float coverage=texture(atlas,uv).r*color.a;
        outColor=vec4(color.rgb*coverage,coverage);
        return;
    }
    if(kind==2){outColor=texture(atlas,uv)*color.a;return;}
    float d=distanceToBox(local,halfSize,(kind==3||kind==4)?radii:corner);
    float aa=max(fwidth(d),0.0001);
    if(kind==6 && d>0) discard;
    vec4 c=color;
    if(kind==3||kind==4){
        float t=kind==3?uv.x+uv.y:length(uv);
        c=texture(atlas,vec2(clamp(t,0,1),0.5));
    }
    if(kind==8||kind==9){
        float shape=distanceToBox(local-original.xy,original.zw,radii);
        float sd=distanceToBox(local-shadow.xy,shadow.zw,corner);
        float outside;
        if(width<=aa*0.5){
            outside=clamp(0.5+sd/aa,0,1);
        } else if(any(lessThanEqual(shadow.zw,vec2(0)))){
            outside=1.0;
        } else if(all(equal(corner,vec4(0)))){
            vec2 p=local-shadow.xy;
            vec2 mass=normalCDF((p+shadow.zw)*(3.0/width))-normalCDF((p-shadow.zw)*(3.0/width));
            outside=1.0-mass.x*mass.y;
        } else {
            outside=normalCDF(vec2(sd*(3.0/width))).x;
        }
        float inside=clamp(0.5-shape/aa,0,1);
        float coverage=kind==9?inside*outside:(1-inside)*(1-outside);
        float a=c.a*coverage;
        outColor=vec4(c.rgb*a,a);
        return;
    }
    if(kind==10){
        vec4 dist=vec4(halfSize.y+local.y,halfSize.x-local.x,halfSize.y-local.y,halfSize.x+local.x);
        vec4 ratio=dist/max(edges,vec4(0.00001));
        int i=ratio.x<=ratio.y?0:1;
        if(ratio.z<ratio[i]) i=2;
        if(ratio.w<ratio[i]) i=3;
        c=sides[i];
        vec2 shift=vec2(edges.w-edges.y,edges.x-edges.z)*0.5;
        vec2 inner=halfSize-vec2(edges.w+edges.y,edges.x+edges.z)*0.5;
        d=max(d,-distanceToBox(local-shift,inner,max(vec4(0),corner-max(edges,edges.wxyz))));
    } else if(width>0) d=max(d,-width-d);
    float a=c.a*clamp(0.5-d/aa,0,1);
    outColor=vec4(c.rgb*a,a);
}

#version 330 core
layout(location=0) in vec4 rect;
layout(location=1) in vec4 data;
layout(location=3) in vec4 tint;
layout(location=4) in vec2 params;
uniform mat3 matrix;
uniform vec2 viewport;
out vec2 local;
out vec2 uv;
flat out vec2 halfSize;
flat out vec4 corner;
flat out vec4 color;
flat out int kind;
flat out float width;
void main(){
    vec2 p=vec2(gl_VertexID&1,gl_VertexID>>1);
    vec2 coord=rect.xy+p*rect.zw;
    if(params.x==7) coord=gl_VertexID==0?rect.xy:(gl_VertexID==1?rect.zw:data.xy);
    vec2 pos=(matrix*vec3(coord,1)).xy;
    gl_Position=vec4(pos/viewport*vec2(2,-2)+vec2(-1,1),0,1);
    halfSize=rect.zw*0.5;
    local=p*rect.zw-halfSize;
    uv=data.xy+p*data.zw;
    corner=data;
    color=tint;
    kind=int(params.x);
    width=params.y;
}

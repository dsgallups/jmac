#version 450
// Vertex shader for vktri.exe. Rotation in push constants:
// rot = (cos, sin, aspect h/w, time).
layout(location = 0) in vec2 inPos;
layout(location = 1) in vec3 inColor;
layout(push_constant) uniform PC { vec4 rot; } pc;
layout(location = 0) out vec3 vColor;
void main() {
    vec2 p = vec2(inPos.x * pc.rot.x - inPos.y * pc.rot.y, inPos.x * pc.rot.y + inPos.y * pc.rot.x);
    p.x *= pc.rot.z;
    gl_Position = vec4(p.x, -p.y, 0.0, 1.0); // Vulkan clip space has +y down
    vColor = inColor;
}

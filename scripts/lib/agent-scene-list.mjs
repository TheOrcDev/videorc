/**
 * What `list_scenes` answers, held to its own output schema in the tool
 * catalog (`protocol-fixtures/agent-tools.json`), the list of what an agent
 * may see: a field missing, of another type or not in the catalog is a fault.
 */

/** Plan 266 M2: the options only the GPUI Studio says. */
const GPUI_SCENE_OPTIONS = ['appScene', 'followsApp', 'savesAudio']

function hasType(value, type) {
  return type === 'integer' ? Number.isInteger(value) : typeof value === type
}

function sceneFault(scene, { properties, required }, index) {
  for (const key of required) {
    if (!(key in scene)) return `${key} is missing`
  }
  for (const [key, value] of Object.entries(scene)) {
    if (!Object.hasOwn(properties, key)) return `${key} is not in the catalog`
    if (!hasType(value, properties[key].type)) return `${key} is not a ${properties[key].type}`
  }
  if (scene.position !== index + 1) return `position is ${scene.position}, not ${index + 1}`
  return null
}

/** The first thing wrong with the list, in words; `null` when it is right. */
export function sceneListFault(catalog, scenes, { gpui }) {
  const tool = catalog.tools.find(({ name }) => name === 'list_scenes')
  const { properties, required } = tool.outputSchema.properties.scenes.items
  const shape = { properties, required: gpui ? [...required, ...GPUI_SCENE_OPTIONS] : required }
  for (const [index, scene] of scenes.entries()) {
    const fault = sceneFault(scene, shape, index)
    if (fault) return `scene ${index + 1}: ${fault}`
  }
  return null
}

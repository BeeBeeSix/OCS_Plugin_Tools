//! Blocks with attributes, placed the way `-INSERT` places them: the reference gets one attribute
//! per attribute definition of the block, moved and scaled with the reference.

use ocs_plugin_api::host::document::entities::{AttributeDefinition, AttributeEntity, Entity, Insert};
use ocs_plugin_api::host::document::types::{Transform, Vector3};
use ocs_plugin_api::host::{Document, EntityType};

pub struct BlockTemplate {
    name: String,
    base: Vector3,
    attdefs: Vec<AttributeDefinition>,
}

impl BlockTemplate {
    pub fn load(doc: &Document, name: &str) -> Result<Self, String> {
        let record = doc
            .block_records
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("block {name} is not in this drawing"))?;
        let base = match doc.get_entity(record.block_entity_handle) {
            Some(EntityType::Block(b)) => b.base_point,
            _ => record.base_point,
        };
        let attdefs = doc
            .entities_in_block(&record.name)
            .filter_map(|e| match e {
                EntityType::AttributeDefinition(d) => Some(d.clone()),
                _ => None,
            })
            .collect();
        Ok(Self { name: record.name.clone(), base, attdefs })
    }

    /// A reference at `pt` (uniform `scale`, `rotation` in radians) on `layer`. The first
    /// attribute that asks for a value gets `value`; the others keep their defaults.
    pub fn instance(&self, pt: [f64; 3], scale: f64, rotation: f64, layer: &str, value: &str) -> EntityType {
        let mut insert = Insert::new(self.name.clone(), Vector3::new(pt[0], pt[1], pt[2]))
            .with_uniform_scale(scale)
            .with_rotation(rotation);
        insert.common.layer = layer.to_string();
        let place = Transform::from_translation(Vector3::new(-self.base.x, -self.base.y, -self.base.z))
            .then(&insert.get_transform());
        let mut valued = false;
        for def in &self.attdefs {
            let takes = !valued && !def.flags.constant && !def.flags.preset;
            let mut attribute = AttributeEntity::from_definition(def, takes.then(|| value.to_string()));
            valued |= takes;
            attribute.apply_transform(&place);
            insert.attributes.push(attribute);
        }
        EntityType::Insert(insert)
    }
}

/// The current dimension scale (`DIMSCALE` of the current dimension style), 1 if unknown.
pub fn dimscale(doc: &Document) -> f64 {
    doc.dim_styles
        .get(&doc.header.current_dimstyle_name)
        .map(|s| s.dimscale)
        .filter(|d| *d > 0.0)
        .unwrap_or(1.0)
}
